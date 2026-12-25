import test from 'node:test';
import assert from 'node:assert/strict';
import { createAccountSwitchPlugin } from '../host/index.js';

function makeHarness({ creds, bridgeHandler, env } = {}) {
  const listeners = new Map();
  const requests = [];
  const ctx = {
    get: (key) => (key === 'credentials' ? creds : undefined),
    on: (event, fn) => {
      listeners.set(event, fn);
      return () => listeners.delete(event);
    },
  };
  const fetch = async (url, init) => {
    const body = JSON.parse(init.body);
    requests.push({ url, auth: init.headers.authorization, body });
    const out = bridgeHandler ? await bridgeHandler(url, body) : { ok: true };
    return {
      ok: true,
      text: async () => JSON.stringify(out),
    };
  };
  const apply = createAccountSwitchPlugin({
    fetch,
    env: env ?? {
      XLINK_BUILTIN_BRIDGE_URL: 'http://127.0.0.1:45678/',
      XLINK_BUILTIN_BRIDGE_TOKEN: 'secret-token',
      XLINK_ACCOUNT_SWITCH_INSTANCE: 'dsh/default',
    },
  });
  apply(ctx);
  return { listeners, requests };
}

test('启动上报 handshake 能力；缺 bridge 时静默 fail-open', async () => {
  const creds = { describe: async () => ({}), set: async () => {}, resolve: async () => ({}) };
  const { requests } = makeHarness({ creds });
  await new Promise((r) => setImmediate(r));
  assert.equal(requests.length, 1);
  assert.match(requests[0].url, /\/v1\/account-switch\/handshake$/);
  assert.equal(requests[0].auth, 'Bearer secret-token');
  assert.deepEqual(requests[0].body.credentials, { describe: true, set: true, resolve: true });

  const empty = makeHarness({ env: {} });
  assert.equal(empty.listeners.size, 0);
});

test('ChatGPT 仅接管 QUOTA；非 QUOTA、非托管路由与无候选直接透传 next()', async () => {
  const { listeners } = makeHarness({
    bridgeHandler: (url, body) => {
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

  // RATE_LIMIT / aborted / 其他 provider 都不调 bridge
  await finish({ config: { provider: 'xlink-openai-chatgpt' }, reason: { kind: 'error', failure: { code: 'RATE_LIMIT' } } }, next);
  await finish({ config: { provider: 'xlink-openai-chatgpt' }, reason: { kind: 'aborted', failure: { code: 'QUOTA' } } }, next);
  await finish({ config: { provider: 'other-provider' }, reason: { kind: 'error', failure: { code: 'QUOTA' } } }, next);
  assert.equal(nextCalls, 3);

  // QUOTA 返回 retry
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

  // 兜底计数器：超过账号数 (2) 后不再返回 retry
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

test('OpenCode beforeResend 校验 describe 与 resolve，失败中止重试并上报冲突', async () => {
  const conflicts = [];
  const written = new Map();
  let mode = 'ok';
  const creds = {
    describe: async () => (mode === 'env' ? { source: 'env', writable: false } : { source: 'file', writable: true }),
    set: async (ref, val) => written.set(ref, val),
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
          writes: [
            { ref: 'OPENCODE_API_KEY', key: 'sk-new-2222' },
            { ref: 'OPENCODE_GO_API_KEY', key: 'sk-new-2222' },
          ],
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

  // 正常写入双路由
  await action.beforeResend();
  assert.equal(written.get('OPENCODE_API_KEY'), 'sk-new-2222');
  assert.equal(written.get('OPENCODE_GO_API_KEY'), 'sk-new-2222');

  // env 来源中止重试并上报冲突
  mode = 'env';
  await assert.rejects(() => action.beforeResend(), /环境变量|不可写/);
  assert.equal(conflicts.length, 1);

  // resolve 校验不一致中止重试并上报冲突
  mode = 'mismatch';
  await assert.rejects(() => action.beforeResend(), /校验不一致/);
  assert.equal(conflicts.length, 2);
});
