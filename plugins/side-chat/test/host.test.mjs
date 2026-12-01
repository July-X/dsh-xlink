import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import {
  FETCH_ROUTE_PATH,
  SIDE_CHAT_PRESET_ID,
  apply,
} from '../host/index.js';
import { createSideChatRegistry, resolveRegistryPath } from '../host/registry.js';

function withTempRoot(fn) {
  const root = mkdtempSync(join(tmpdir(), 'side-chat-host-test-'));
  try {
    return fn(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function createHarness({ dshHome, extraServices = {} } = {}) {
  const registeredRoutes = new Map();
  const registeredPresets = [];
  const handlers = new Map();
  const effectCleanups = [];

  const services = {
    connection: {
      fetch: {
        register(spec) {
          registeredRoutes.set(spec.path, spec);
          return () => registeredRoutes.delete(spec.path);
        },
      },
    },
    ...extraServices,
  };

  const makeCtx = () => ({
    logger: { warn() {}, info() {} },
    connection: services.connection,
    get(key) {
      return services[key];
    },
    inject(deps, cb) {
      if (deps.every((d) => services[d] !== undefined)) {
        const scoped = {
          ...Object.fromEntries(deps.map((d) => [d, services[d]])),
          effect(fn) {
            const res = fn();
            if (typeof res === 'function') effectCleanups.push(res);
            return () => {};
          },
        };
        cb(scoped);
      }
      return () => {};
    },
    effect(fn) {
      const res = fn();
      if (typeof res === 'function') effectCleanups.push(res);
      return () => {};
    },
    on(event, cb) {
      const list = handlers.get(event) ?? [];
      list.push(cb);
      handlers.set(event, list);
      return () => {};
    },
  });

  if (services.agentPresets) {
    const origRegister = services.agentPresets.register;
    services.agentPresets.register = async (def) => {
      registeredPresets.push(def);
      return origRegister ? origRegister(def) : () => {};
    };
  }

  const prevHome = process.env.DSH_HOME;
  const prevProfile = process.env.DSH_PROFILE;
  const prevRoot = process.env.DSH_XLINK_SIDE_CHAT_ROOT;
  if (dshHome !== undefined) process.env.DSH_HOME = dshHome;
  else delete process.env.DSH_HOME;
  process.env.DSH_PROFILE = 'web';
  delete process.env.DSH_XLINK_SIDE_CHAT_ROOT;

  const ctx = makeCtx();
  apply(ctx);

  const callRoute = async (method, payload = {}) => {
    const route = registeredRoutes.get(FETCH_ROUTE_PATH);
    assert.ok(route, `应注册 exact fetch route ${FETCH_ROUTE_PATH}`);
    const req = new Request(`http://127.0.0.1${FETCH_ROUTE_PATH}`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ type: 'client-request', rpcId: 'rpc-1', method, payload }),
    });
    const res = await route.fetch(req);
    const body = await res.json();
    assert.equal(body.type, 'server-response');
    assert.equal(body.rpcId, 'rpc-1');
    return body.result;
  };

  const cleanup = () => {
    if (prevHome === undefined) delete process.env.DSH_HOME;
    else process.env.DSH_HOME = prevHome;
    if (prevProfile === undefined) delete process.env.DSH_PROFILE;
    else process.env.DSH_PROFILE = prevProfile;
    if (prevRoot === undefined) delete process.env.DSH_XLINK_SIDE_CHAT_ROOT;
    else process.env.DSH_XLINK_SIDE_CHAT_ROOT = prevRoot;
  };

  return { registeredRoutes, registeredPresets, handlers, callRoute, cleanup };
}

test('resolveRegistryPath 严格依赖 DSH_HOME 或显式覆盖，缺失时返回 null', () => {
  assert.equal(resolveRegistryPath({}), null);
  assert.equal(resolveRegistryPath({ DSH_HOME: '   ' }), null);
  const resolved = resolveRegistryPath({ DSH_HOME: '/tmp/dsh-home', DSH_PROFILE: 'web/dev' });
  assert.equal(resolved, join('/tmp/dsh-home', 'side-chat', 'web_dev', 'registry.json'));
  const overridden = resolveRegistryPath({ DSH_XLINK_SIDE_CHAT_ROOT: '/tmp/custom-sc', DSH_HOME: '/tmp/ignored' });
  assert.equal(overridden, join('/tmp/custom-sc', 'registry.json'));
});

test('createSideChatRegistry 原子读写并拒绝静默吞掉损坏 JSON', () => {
  withTempRoot((root) => {
    const filePath = join(root, 'nested', 'registry.json');
    const reg = createSideChatRegistry({ filePath });
    assert.deepEqual(reg.list(), []);
    assert.equal(reg.get('s1'), null);

    const saved = reg.upsert('s1', { status: 'draft', formalSessionId: 'f1' });
    assert.equal(saved.sideSessionId, 's1');
    assert.equal(saved.status, 'draft');
    assert.equal(reg.get('s1')?.formalSessionId, 'f1');

    const raw = JSON.parse(readFileSync(filePath, 'utf8'));
    assert.equal(raw.entries.s1.formalSessionId, 'f1');

    reg.setLastModel({ provider: 'fake-b', model: 'same-model' });
    assert.deepEqual(reg.getLastModel(), { provider: 'fake-b', model: 'same-model' });
    reg.upsert('s2', { parentSessionId: 'p1', status: 'active' });
    assert.equal(reg.findActiveByParent('p1')?.sideSessionId, 's2');

    reg.clear();
    assert.deepEqual(reg.list(), []);
    assert.equal(reg.getLastModel(), null);

    writeFileSync(filePath, '{not-valid-json', 'utf8');
    assert.throws(() => reg.load());
  });
});

test('getForParent / bindParent / discard 与 selectModel 协同维护状态与安全守卫', async () => {
  await withTempRoot(async (root) => {
    const archived = [];
    const sessions = new Map([
      ['side-1', { header: { id: 'side-1', isSeeded: false, agentPreset: SIDE_CHAT_PRESET_ID }, events: [] }],
    ]);

    const h = createHarness({
      dshHome: root,
      extraServices: {
        sessionController: {
          async resolveAgent(sessionId) {
            if (!sessions.has(sessionId)) {
              return { error: { code: 'session/not-found', message: 'missing', details: { sessionId } } };
            }
            return { agent: { id: sessionId, model: { select() {} } } };
          },
          async fork({ sessionId }) {
            const formalId = `formal-${sessionId}`;
            sessions.set(formalId, { header: { id: formalId, isSeeded: true }, events: [] });
            return { sessionId: formalId };
          },
          async rename({ title }) {
            return { title, seq: 1 };
          },
        },
        llm: {
          async isModelInCatalog() { return true; },
          async resolveCallConfig() {},
        },
        sessionQuery: {
          async listSessions() {
            return [...sessions.values()].map((s) => ({ header: s.header }));
          },
          async observeSession(sessionId) {
            const found = sessions.get(sessionId);
            return { header: found.header, events: found.events, [Symbol.dispose]() {} };
          },
        },
        workspaceRegistry: {
          get archivedSessionIds() { return archived; },
          async archiveSession(sessionId) {
            if (!archived.includes(sessionId)) archived.push(sessionId);
          },
        },
      },
    });

    try {
      const bound = await h.callRoute('bindParent', {
        parentSessionId: 'parent-1',
        sideSessionId: 'side-1',
        workspaceId: 'ws-1',
        title: '临时侧聊：测试',
      });
      assert.equal(bound.ok, true);
      assert.equal(bound.value.entry.parentSessionId, 'parent-1');

      const sel = await h.callRoute('selectModel', {
        sessionId: 'side-1',
        provider: 'fake-b',
        model: 'same-model',
      });
      assert.equal(sel.ok, true);

      const active = await h.callRoute('getForParent', { parentSessionId: 'parent-1' });
      assert.equal(active.ok, true);
      assert.equal(active.value.active?.sideSessionId, 'side-1');
      assert.deepEqual(active.value.lastModel, { provider: 'fake-b', model: 'same-model' });

      // 未登记的会话（例如父会话）绝不能被丢弃
      const denyUnknown = await h.callRoute('discard', { sideSessionId: 'parent-1' });
      assert.equal(denyUnknown.ok, false);
      assert.equal(denyUnknown.error.code, 'side-chat/not-registered');
      assert.equal(archived.includes('parent-1'), false);

      const discarded = await h.callRoute('discard', { sideSessionId: 'side-1' });
      assert.equal(discarded.ok, true);
      assert.equal(archived.includes('side-1'), true);

      const afterDiscard = await h.callRoute('getForParent', { parentSessionId: 'parent-1' });
      assert.equal(afterDiscard.value.active, null);
      assert.deepEqual(afterDiscard.value.lastModel, { provider: 'fake-b', model: 'same-model' });

      // 已转正的会话不得作为临时侧聊被丢弃
      sessions.set('side-2', { header: { id: 'side-2', isSeeded: false }, events: [] });
      await h.callRoute('bindParent', { parentSessionId: 'parent-2', sideSessionId: 'side-2' });
      const promoted = await h.callRoute('promote', { sideSessionId: 'side-2', title: '已转正' });
      assert.equal(promoted.ok, true);
      const denyFormal = await h.callRoute('discard', { sideSessionId: 'side-2' });
      assert.equal(denyFormal.ok, false);
      assert.equal(denyFormal.error.code, 'side-chat/already-formal');
    } finally {
      h.cleanup();
    }
  });
});

test('selectModel 只调 agent.model.select，不写 profile 默认，并在无效模型时返回 session/model-unavailable', async () => {
  const selectedCalls = [];
  let defaultSaved = false;
  const h = createHarness({
    extraServices: {
      agentDefaultModel: {
        saveSelection() { defaultSaved = true; },
      },
      sessionController: {
        async resolveAgent(sessionId) {
          if (sessionId !== 'side-1') {
            return { error: { code: 'session/not-found', message: 'missing', details: { sessionId } } };
          }
          return {
            agent: {
              id: 'side-1',
              model: { select(sel) { selectedCalls.push(sel); } },
            },
          };
        },
      },
      llm: {
        async isModelInCatalog(provider, model) {
          return provider === 'fake-b' && model === 'same-model';
        },
        async resolveCallConfig(sel) {
          if (sel.reasoningEffort === 'bad') throw new Error('unsupported effort');
        },
      },
    },
  });
  try {
    const ok = await h.callRoute('selectModel', {
      sessionId: 'side-1',
      provider: 'fake-b',
      model: 'same-model',
    });
    assert.equal(ok.ok, true);
    assert.deepEqual(ok.value.selected, { provider: 'fake-b', model: 'same-model' });
    assert.deepEqual(selectedCalls, [{ provider: 'fake-b', model: 'same-model' }]);
    assert.equal(defaultSaved, false, '不得写 profile 默认模型');

    const missingModel = await h.callRoute('selectModel', {
      sessionId: 'side-1',
      provider: 'fake-b',
      model: 'non-existent',
    });
    assert.equal(missingModel.ok, false);
    assert.equal(missingModel.error.code, 'session/model-unavailable');

    const badConfig = await h.callRoute('selectModel', {
      sessionId: 'side-1',
      provider: 'fake-b',
      model: 'same-model',
      reasoningEffort: 'bad',
    });
    assert.equal(badConfig.ok, false);
    assert.equal(badConfig.error.code, 'session/model-unavailable');
  } finally {
    h.cleanup();
  }
});

test('agent/created 仅对侧聊 preset 调用 tools.restrict({ allow: [] })，普通会话不受影响', () => {
  const restrictCalls = [];
  const h = createHarness({
    extraServices: {
      agentPresets: {
        composedPreset(agentCtx) {
          return agentCtx.__preset;
        },
        presetForSession(session) {
          return session?.header?.agentPreset;
        },
      },
    },
  });
  try {
    const onCreated = h.handlers.get('agent/created')?.[0];
    assert.equal(typeof onCreated, 'function');

    onCreated({
      agent: {
        session: { id: 'side-1', header: { agentPreset: SIDE_CHAT_PRESET_ID } },
        ctx: {
          __preset: SIDE_CHAT_PRESET_ID,
          tools: { restrict(filter) { restrictCalls.push({ id: 'side-1', filter }); } },
        },
      },
    });
    onCreated({
      agent: {
        session: { id: 'main-1', header: { agentPreset: 'standard' } },
        ctx: {
          __preset: 'standard',
          tools: { restrict(filter) { restrictCalls.push({ id: 'main-1', filter }); } },
        },
      },
    });

    assert.deepEqual(restrictCalls, [{ id: 'side-1', filter: { allow: [] } }]);
  } finally {
    h.cleanup();
  }
});

test('promote 支持正常 fork 转正、重复调用幂等，以及登记表丢失后按首条消息 id 回查幂等', async () => {
  await withTempRoot(async (root) => {
    let forkCount = 0;
    const archived = [];
    const renames = [];
    let disposedCount = 0;
    let openObservations = 0;

    const sessions = new Map([
      ['side-1', {
        header: { id: 'side-1', isSeeded: false, agentPreset: SIDE_CHAT_PRESET_ID },
        events: [
          { seq: 0, type: 'user/message', data: { id: 'msg-anchor-1', content: [{ type: 'text', text: 'q1' }] } },
          { seq: 1, type: 'turn/end', data: {} },
        ],
      }],
    ]);

    const h = createHarness({
      dshHome: root,
      extraServices: {
        sessionController: {
          async fork({ sessionId }) {
            forkCount += 1;
            const formalId = `formal-${forkCount}`;
            const src = sessions.get(sessionId);
            sessions.set(formalId, {
              header: { id: formalId, isSeeded: true, agentPreset: src.header.agentPreset },
              events: [...src.events, { seq: 2, type: 'session/end-seed', data: { inherited: true } }],
            });
            return { sessionId: formalId };
          },
          async rename({ sessionId, title }) {
            renames.push({ sessionId, title });
            return { title, seq: 3 };
          },
        },
        sessionQuery: {
          async listSessions() {
            return [...sessions.values()].map((s) => ({ header: s.header }));
          },
          async observeSession(sessionId) {
            openObservations += 1;
            const found = sessions.get(sessionId);
            return {
              header: found.header,
              events: found.events,
              [Symbol.dispose]() {
                openObservations -= 1;
                disposedCount += 1;
              },
            };
          },
        },
        workspaceRegistry: {
          get archivedSessionIds() {
            return archived;
          },
          async archiveSession(sessionId) {
            if (!archived.includes(sessionId)) archived.push(sessionId);
          },
        },
      },
    });

    try {
      const first = await h.callRoute('promote', { sideSessionId: 'side-1', title: '正式标题' });
      assert.equal(first.ok, true);
      assert.equal(first.value.formalSessionId, 'formal-1');
      assert.equal(first.value.reused, false);
      assert.equal(forkCount, 1);
      assert.deepEqual(archived, ['side-1']);
      assert.equal(renames.length, 1);

      // 重复调用 promote：直接命中登记表，不得二次 fork。
      const second = await h.callRoute('promote', { sideSessionId: 'side-1', title: '正式标题' });
      assert.equal(second.ok, true);
      assert.equal(second.value.formalSessionId, 'formal-1');
      assert.equal(second.value.reused, true);
      assert.equal(forkCount, 1);

      // 模拟登记表丢失：清空登记表后再次 promote，应按 anchorMessageId 回查到 formal-1。
      const cleared = await h.callRoute('registry', { action: 'clear' });
      assert.equal(cleared.ok, true);
      const recovered = await h.callRoute('promote', { sideSessionId: 'side-1', title: '正式标题' });
      assert.equal(recovered.ok, true);
      assert.equal(recovered.value.formalSessionId, 'formal-1');
      assert.equal(recovered.value.reused, true);
      assert.equal(forkCount, 1);
      assert.equal(openObservations, 0, '所有 observeSession 租约必须释放');
      assert.ok(disposedCount > 0);
    } finally {
      h.cleanup();
    }
  });
});
