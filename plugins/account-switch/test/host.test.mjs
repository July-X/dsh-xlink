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
    settingsNs: 'llm-pi-ai',
    settingsPath: ['providers', provider],
    ...(nativeAuth[provider] ? { nativeAuth: nativeAuth[provider] } : {}),
  }));
  const profiles = Object.fromEntries(entries.map(([provider, ref]) => [
    provider,
    ref && typeof ref === 'object' ? ref : { apiKeyEnv: ref },
  ]));
  return {
    llm: { listConfigurableProviders: () => providers },
    settings: { describe: () => [{ ns: 'llm-pi-ai', value: { providers: profiles } }] },
  };
}

function makeHarness({ creds, getCredentials, bridgeHandler, env, routes, modelOptions, inject = true } = {}) {
  const listeners = new Map();
  const requests = [];
  const injections = [];
  const logs = [];
  const services = modelServices(routes, modelOptions);
  const ctx = {
    logger: { warn: (line) => logs.push(line) },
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
        ? { chatgpt: true, opencode: true, minimaxCn: true, ...out } : out),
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
  return { listeners, requests, injections, logs };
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
  for (const [provider, ready] of [['opencode', true], ['xlink-openai-chatgpt', false]]) {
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
    config: { provider: 'opencode' },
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
    config: { provider: 'opencode' }, reason: { kind: 'error', failure: { code: 'QUOTA' } },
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
    routes: { 'minimax-cn': 'MINIMAX_CN_API_KEY', opencode: 'OPENCODE_API_KEY' },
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
  await finish('opencode', 3, exhausted);
  await finish('xlink-openai-chatgpt', 4, exhausted);
  assert.deepEqual(quotaBodies.map((body) => [body.provider, body.quotaExhausted]), [
    ['minimax-cn', true],
    ['minimax-cn', false],
    ['opencode', false],
    ['xlink-openai-chatgpt', false],
  ]);
});

test('OpenCode 只使用模型设置的实际 apiKeyEnv，并上报当前 Key 指纹', async () => {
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
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode' } }, async () => {});
  assert.deepEqual([...syncRequest.refs].sort(), ['CUSTOM_GO_KEY', 'CUSTOM_ZEN_KEY']);
  assert.deepEqual(syncRequest.fingerprints, {
    CUSTOM_GO_KEY: sha('sk-old'),
    CUSTOM_ZEN_KEY: sha('sk-old'),
  });
  assert.equal(values.get('CUSTOM_ZEN_KEY'), 'sk-new-2222');
  assert.equal(values.get('CUSTOM_GO_KEY'), 'sk-new-2222');
});

for (const clearing of [false, true]) {
  test(`并发 pre-step 在${clearing ? '清理' : '写入'}后重新读取指纹，不误报冲突`, async () => {
    const ref = 'CUSTOM_KEY';
    const { creds, values } = writableOpenCodeCreds(new Map([[ref, 'old']]));
    const syncs = [];
    const { listeners } = makeHarness({
      creds,
      routes: { opencode: ref },
      bridgeHandler: (url, body) => {
        if (!url.endsWith('/sync')) return { ok: true };
        syncs.push(body);
        if (syncs.length > 1) return { ok: true, revision: 2 };
        return { ok: true, revision: 2, ...(clearing
          ? { clears: [ref] } : { writes: [{ ref, key: 'new' }] }) };
      },
    });
    const step = () => listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode' } });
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
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode' } }, async () => {});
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
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode' } }, async () => {});
  assert.equal(setCalls, 0);
  assert.equal(conflictReports, 0);
});

test('清理第二个引用前复核指纹，保留清理期间用户换入的 Key', async () => {
  const first = 'OPENCODE_API_KEY';
  const second = 'OPENCODE_GO_API_KEY';
  const { creds, values, unsets } = writableOpenCodeCreds(new Map([[first, 'old'], [second, 'old']]));
  const unset = creds.unset;
  creds.unset = async (ref) => {
    await unset(ref);
    if (ref === first) values.set(second, 'user-edited');
  };
  const { listeners, requests } = makeHarness({
    creds,
    bridgeHandler: (_, body) => ({ ok: true, clears: body.refs }),
  });
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode' } });
  assert.deepEqual(unsets, [first]);
  assert.equal(values.get(second), 'user-edited');
  assert.equal(requests.at(-1).body.conflict.code, 'credential-conflict');
});

test('移除最后一个账号后按 clears 清理已管理的引用', async () => {
  const initial = new Map([
    ['OPENCODE_API_KEY', 'sk-old'],
    ['OPENCODE_GO_API_KEY', 'sk-old'],
  ]);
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
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode' } }, async () => {});
  assert.equal(values.size, 0);
  assert.deepEqual([...unsets].sort(), ['OPENCODE_API_KEY', 'OPENCODE_GO_API_KEY']);
});

test('OpenCode 写入前检查全部引用，发现环境来源就拒绝整次写入', async () => {
  const conflicts = [];
  let unsets = 0;
  const values = new Map([
    ['OPENCODE_API_KEY', 'sk-byte-mismatch'],
    ['OPENCODE_GO_API_KEY', 'sk-old'],
  ]);
  const creds = {
    describe: async (ref) => ({ configured: true, source: ref === 'OPENCODE_API_KEY' ? 'env' : 'file', writable: true }),
    set: async (ref, value) => {
      if (ref === 'OPENCODE_API_KEY') throw new Error('must not write env');
      values.set(ref, value);
    },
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
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode' } }, async () => {});
  assert.equal(values.get('OPENCODE_GO_API_KEY'), 'sk-old');
  assert.equal(unsets, 0);
  assert.equal(conflicts.length, 1);
  assert.match(conflicts[0].detail, /env/);
});

test('第二项写入成功但回读抛错时，两项都恢复原值', async () => {
  const initial = new Map([['OPENCODE_API_KEY', 'old'], ['OPENCODE_GO_API_KEY', 'old']]);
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
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode' } });
  assert.ok(failed);
  assert.deepEqual(values, initial);
  assert.equal(requests.at(-1).body.conflict.code, 'credential-conflict');
});

test('OpenCode 写入一半失败时恢复已写入的引用并上报冲突', async () => {
  const conflicts = [];
  const values = new Map([
    ['OPENCODE_API_KEY', 'sk-old'],
    ['OPENCODE_GO_API_KEY', 'sk-old'],
  ]);
  let setCalls = 0;
  const creds = {
    describe: async () => ({ configured: true, source: 'file', writable: true }),
    set: async (ref, value) => {
      setCalls += 1;
      if (setCalls === 2) throw new Error('disk full');
      values.set(ref, value);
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
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode' } }, async () => {});
  assert.equal(values.get('OPENCODE_API_KEY'), 'sk-old');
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
    { agent: { id: 'a2' }, turn: 1, step: 1, attemptId: 's:1', startTime: 100, config: { provider: 'opencode' }, reason: { kind: 'error', failure: { code: 'QUOTA' } } },
    async () => undefined,
  );
  assert.equal(action.kind, 'retry');
  assert.equal(typeof action.beforeResend, 'function');
  await action.beforeResend();
  assert.equal(written.get('OPENCODE_API_KEY'), 'sk-new-2222');
  assert.equal(written.get('OPENCODE_GO_API_KEY'), 'sk-new-2222');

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
      { agent: { id: 'a3' }, turn: 1, step: 1, attemptId: 's:1', startTime: 100, config: { provider: 'opencode' }, reason: { kind: 'error', failure: { code: 'QUOTA' } } },
      async () => undefined,
    );
    await assert.rejects(() => action.beforeResend(), pattern);
  }
});

test('OpenCode pre-step 先循环处理用量阈值切换，再同步最终账号', async () => {
  const { creds, values } = writableOpenCodeCreds(new Map([
    ['OPENCODE_API_KEY', 'sk-old'],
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
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode' } }, async () => {});
  assert.equal(guardCalls, 4);
  assert.equal(syncCalls, 1);
  assert.equal(values.get('OPENCODE_API_KEY'), 'sk-final');
  assert.equal(values.get('OPENCODE_GO_API_KEY'), 'sk-final');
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
      opencode: 'OPENCODE_API_KEY',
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
  await preStep({ modelSelection: { provider: 'opencode' } }, async () => {});
  await preStep({ modelSelection: { provider: 'minimax-cn' } }, async () => {});
  await preStep({ modelSelection: { provider: 'opencode' } }, async () => {});
  await preStep({ modelSelection: { provider: 'minimax-cn' } }, async () => {});
  assert.deepEqual(observed, [
    { provider: 'opencode', appliedRevision: null },
    { provider: 'minimax-cn', appliedRevision: null },
    { provider: 'opencode', appliedRevision: 10 },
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
