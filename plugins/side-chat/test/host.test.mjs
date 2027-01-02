import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { apply as applyPreset } from '../../side-chat-preset/host/index.js';
import { contextForModel } from '../host/context.js';
import {
  FETCH_ROUTE_PATH,
  SIDE_CHAT_PRESET_ID,
  apply,
} from '../host/index.js';
import {
  MAX_SEND_BYTES,
  createSideChatRegistry,
  resolveRegistryPath,
} from '../host/registry.js';

async function withTempRoot(fn) {
  const root = mkdtempSync(join(tmpdir(), 'side-chat-host-test-'));
  try {
    return await fn(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function createHarness({ dshHome, extraServices = {}, allowClear = true } = {}) {
  const registeredRoutes = new Map();
  const effectCleanups = [];
  const listeners = {};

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
    provide(key, service) {
      services[key] = service;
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
    on(name, listener) { listeners[name] = listener; return () => {}; },
  });

  const prevHome = process.env.DSH_HOME;
  const prevProfile = process.env.DSH_PROFILE;
  const prevRoot = process.env.DSH_XLINK_SIDE_CHAT_ROOT;
  const prevAllowClear = process.env.DSH_XLINK_SIDE_CHAT_ALLOW_CLEAR;
  if (dshHome !== undefined) process.env.DSH_HOME = dshHome;
  else delete process.env.DSH_HOME;
  process.env.DSH_PROFILE = 'web';
  process.env.DSH_XLINK_SIDE_CHAT_ALLOW_CLEAR = allowClear ? '1' : '0';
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
    if (prevAllowClear === undefined) delete process.env.DSH_XLINK_SIDE_CHAT_ALLOW_CLEAR;
    else process.env.DSH_XLINK_SIDE_CHAT_ALLOW_CLEAR = prevAllowClear;
  };

  return { registeredRoutes, callRoute, cleanup, services, listeners };
}

for (const [priorTurns, completedWithoutAssistant] of [[0, false], [1, false], [3, false], [0, true]]) test(
  completedWithoutAssistant
    ? 'Gemini 回合 completed 但没有助手消息时有意保留草稿，允许改稿重发'
    : `Gemini 在 ${priorTurns} 轮 DSH 后仍预检，失败可重发并保留快照`, async () => {
  const root = mkdtempSync(join(tmpdir(), 'xlink-side-gemini-draft-'));
  const threadId = '00000000-0000-4000-8000-000000000101';
  const sideSessionId = 'session-xlink-side-' + threadId;
  const parent = { id: 'parent', cwd: root };
  const sessions = new Map([[parent.id, { header: parent, events: [] }]]);
  const model = { provider: 'xlink-antigravity-native', model: 'gemini' };
  const dsh = { provider: 'fake', model: 'model' };
  const olderParent = 'OLDER_PARENT_' + 'a'.repeat(400);
  let blockedBy;
  let agent;
  let provider;
  let renderParent;
  let mountPreset;
  const contexts = [];
  let admissions = 0;
  const h = createHarness({ dshHome: root, extraServices: {
    sessionQuery: {
      listSessions: async () => [...sessions.values()],
      observeSession: async (id) => ({ ...sessions.get(id), [Symbol.dispose]() {} }),
      readSurface: async () => ({ events: [
        { type: 'user/message', data: { source: { kind: 'user' }, content: [{ type: 'text', text: olderParent }] } },
        { type: 'user/message', data: { source: { kind: 'user' }, content: [{ type: 'text', text: '父会话标记' }] } },
      ] }),
    },
    workspaceRegistry: { archivedSessionIds: [] },
    agentPresets: { mount() {} },
    llm: { isModelInCatalog: async () => true, resolveCallConfig: async () => ({}) },
    agents: {
      get: () => agent,
      async create({ sessionId, meta }) {
        const header = { id: sessionId, ...meta };
        const events = [];
        sessions.set(sessionId, { header, events });
        agent = {
          session: { id: sessionId, header, snapshotEvents: () => events },
          ctx: { systemPrompt: { section() {}, suppressRuntimeContext() {}, context({ text }) { renderParent = text; } } },
          model: { select(value) { provider = value.provider; } },
          inbox: {
            nextTurn: [],
            remove(id) {
              assert.equal(this.nextTurn[0].id, id);
              this.nextTurn = [];
              events.push({ type: 'agent/inbox/spliced', data: { target: 'next-turn', start: 0, removedCount: 1, inserted: [], outcome: 'canceled' } });
            },
          },
        };
        mountPreset({ agent });
      },
    },
    sessionController: {
      resolveAgent: async () => ({ agent }),
      rename: async () => {},
      async prompt({ requestId }) {
        admissions++;
        contexts.push(renderParent());
        const events = agent.session.snapshotEvents();
        const message = { id: requestId, source: { rpcId: requestId } };
        if (priorTurns === 3 && requestId === 'one') {
          events.push({ type: 'agent/inbox/spliced', data: { target: 'next-turn', start: 0, inserted: [message] } });
        } else {
          events.push({ type: 'turn/start', data: { turn: admissions } }, { type: 'user/message', data: message });
        }
      },
    },
    xlinkAntigravitySideChatReady: async () => {
      if (blockedBy) throw Object.assign(new Error(blockedBy), { bridgeCode: blockedBy });
    },
  } });
  try {
    applyPreset({
      agentPresets: { register() {} }, get: (key) => h.services[key],
      effect(fn) { fn(); }, on(_event, fn) { mountPreset = fn; },
    });
    const scope = { parentSessionId: parent.id, threadId };
    const quotes = priorTurns === 1 || completedWithoutAssistant ? [{ id: 'quote', text: '保留引用' }] : [];
    const prompt = quotes.length ? '[引用材料 1]\n保留引用\n[/引用材料]\n\n保留这段文字' : '保留这段文字';
    const draft = { draft: '保留这段文字', quotes, pendingRequest: { requestId: 'one', text: prompt } };
    const prepared = await h.services.xlinkSideChatSetupSession(parent.id, sideSessionId);
    assert.deepEqual(prepared, { id: sideSessionId, header: { origin: 'side', cwd: root } });
    assert.equal(sessions.size, 1);
    const initial = (await h.callRoute('getForParent', { ...scope, includeParentContext: true })).value.parentState.parentContext;
    const finish = (kind, reply = false, interrupted = false) => {
      if (reply) agent.session.snapshotEvents().push({
        type: 'assistant/message', data: { message: { source: { provider } }, interrupted },
      });
      const event = { type: 'turn/end', data: { reason: { kind } } };
      agent.session.snapshotEvents().push(event);
      h.listeners['session/event'](agent.session, event);
    };
    for (let index = 0; index < priorTurns; index++) {
      assert.equal((await h.callRoute('send', {
        ...scope, requestId: `dsh-${index}`, content: [{ type: 'text', text: 'DSH 问题' }], model: dsh,
      })).ok, true);
      finish('completed', true);
      assert.match(contexts.at(-1), /父会话标记/u);
    }
    assert.equal((await h.callRoute('saveDraft', { ...scope, ...draft })).ok, true);
    const send = { ...scope, requestId: 'one', content: [{ type: 'text', text: prompt }], model };
    for (blockedBy of ['confirmation_required', 'needs_login']) {
      const rejected = await h.callRoute('send', send);
      assert.equal(rejected.error.code, blockedBy, JSON.stringify(rejected));
      const state = (await h.callRoute('getForParent', scope)).value;
      assert.equal(state.parentState.draft, draft.draft);
      assert.equal(state.parentState.pendingRequest.requestId, 'one');
      assert.equal(admissions, priorTurns);
      assert.equal(state.active.parentContextCommitted === true, priorTurns > 0);
      assert.equal(state.parentState.parentContext?.turns[0], priorTurns > 0 ? undefined : initial.turns[0]);
    }
    const modeChecked = await h.services.xlinkSideChatModeAccess(sideSessionId, () => {
      blockedBy = '';
      return 'ready';
    });
    assert.equal(modeChecked, 'ready');
    assert.equal((await h.callRoute('getForParent', scope)).value.parentState.draft, draft.draft);
    const admitted = await h.callRoute('send', send);
    assert.equal(admitted.value.keepDraft, true, JSON.stringify(admitted));
    if (priorTurns === 3) {
      const budget = Buffer.byteLength(contexts[0]) - Buffer.byteLength('\n\n主会话提问：\n' + olderParent);
      const limited = h.services.xlinkSideChatParentContext(agent.session, budget);
      assert.match(limited, /父会话标记/u);
      assert.doesNotMatch(limited, /OLDER_PARENT_/u);
      assert.equal(h.services.xlinkSideChatParentContext({ header: agent.session.header }), contexts[0]);
    }
    assert.equal((await h.callRoute('send', send)).value.alreadyAdmitted, true);
    assert.equal(admissions, priorTurns + 1);
    if (priorTurns === 3) {
      assert.equal((await h.callRoute('getForParent', scope)).value.parentState.pendingRequest.requestId, 'one');
      agent.inbox.nextTurn = [{ id: 'one', source: { rpcId: 'one' } }];
      agent.session.snapshotEvents().push(
        { type: 'turn/start', data: { turn: admissions } },
        { type: 'agent/inbox/spliced', data: { target: 'next-turn', start: 0, removedCount: 1, inserted: [] } },
        { type: 'agent/inbox/spliced', data: { target: 'next-turn', start: 0, inserted: agent.inbox.nextTurn } },
      );
    }
    const terminal = completedWithoutAssistant ? 'completed' : priorTurns === 1 ? 'aborted' : 'error';
    finish(terminal, priorTurns !== 0, false);
    const { active: failedEntry, parentState: failedDraft } = (await h.callRoute('getForParent', scope)).value;
    assert.equal(failedDraft.draft, draft.draft);
    assert.deepEqual(failedDraft.quotes.map(({ id, text }) => ({ id, text })), quotes);
    assert.equal(failedDraft.pendingRequest, null);
    if (completedWithoutAssistant) {
      assert.ok(initial);
      assert.deepEqual(failedDraft.parentContext, initial);
      assert.equal(Boolean(failedEntry.parentContextCommitted), false);
    }
    assert.deepEqual(agent.inbox.nextTurn, []);
    assert.equal((await h.callRoute('send', send)).error.code, 'side-chat/request-failed');
    const updatedDraft = '修改后的侧聊问题';
    const updatedText = prompt.replace(draft.draft, updatedDraft);
    await h.callRoute('saveDraft', { ...scope, draft: updatedDraft, pendingRequest: { requestId: 'two', text: updatedText } });
    assert.equal((await h.callRoute('send', {
      ...send, requestId: 'two', content: [{ type: 'text', text: updatedText }],
    })).value.keepDraft, true);
    assert.equal(admissions, priorTurns + 2);
    finish('completed', true);
    const final = (await h.callRoute('getForParent', scope)).value;
    assert.equal(final.parentState.draft, '');
    assert.equal(final.parentState.pendingRequest, null);
    assert.equal(final.active.parentContextCommitted, true);
    if (!completedWithoutAssistant) {
      assert.equal((await h.callRoute('send', { ...send, requestId: 'back-to-dsh', model: dsh })).ok, true);
      assert.match(contexts.at(-1), /父会话标记/u);
      assert.equal(contexts.at(-1), contexts[0]);
    }
  } finally {
    h.cleanup();
    rmSync(root, { force: true, recursive: true });
  }
});

test('主会话上下文冻结有效文本、保留摘要，按模型窗口优先保留最近轮次', async () => {
  const user = (text, kind = 'user') => ({
    type: 'user/message', data: { source: { kind }, content: [{ type: 'text', text }] },
  });
  const assistant = (text) => ({
    type: 'assistant/message', data: { message: { content: [{ kind: 'reasoning', text: '内部推理' }, { kind: 'text', text }] } },
  });
  const events = [
    user('旧总结', 'compact-checkpoint'),
    user('更早的选项'), assistant('早期回答'.repeat(1000)),
    user('对比两个方案'), user('隐藏提示', 'runtime-context'),
    { type: 'tool/result', data: { text: '工具输出' } },
    assistant('A 方案：调整资源。' + '中文🙂'.repeat(100)),
  ];
  await withTempRoot(async (root) => {
    let reads = 0;
    const harness = createHarness({ dshHome: root, extraServices: {
      sessionQuery: {
        async listSessions() { return []; },
        async readSurface(id) {
          assert.equal(id, 'parent');
          reads++;
          return { session: { id }, capturedThroughSeq: events.length, events: [...events] };
        },
      },
    } });
    const address = { parentSessionId: 'parent', threadId: '00000000-0000-4000-8000-000000000003', includeParentContext: true };
    try {
      const result = await harness.callRoute('getForParent', address);
      assert.equal(result.ok, true);
      const { parentContext } = result.value.parentState;
      assert.equal(parentContext.turns.length, 2);
      assert.match(parentContext.summary, /旧总结/u);
      assert.doesNotMatch(JSON.stringify(parentContext), /隐藏提示|工具输出|内部推理/u);
      assert.equal(contextForModel(parentContext, 32768, 256).truncated, false);
      const fitted = contextForModel(parentContext, 4096, 256);
      assert.equal(fitted.truncated, true);
      assert.equal(fitted.turns, 1);
      assert.match(fitted.text, /对比两个方案/u);
      assert.doesNotMatch(fitted.text, /更早的选项|�/u);
      events.push(user('创建侧聊后才出现的消息'));
      const reopened = await harness.callRoute('getForParent', address);
      assert.equal(reads, 1);
      assert.deepEqual(reopened.value.parentState.parentContext, parentContext);
      await harness.callRoute('saveDraft', { ...address, dropParentContext: true });
      assert.equal((await harness.callRoute('getForParent', address)).value.parentState.parentContext, null);
      assert.equal(reads, 1);
    } finally {
      harness.cleanup();
    }
  });
});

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
    assert.equal(reg.findByFormalId('f1')?.sideSessionId, 's1');

    const raw = JSON.parse(readFileSync(filePath, 'utf8'));
    assert.equal(raw.entries.s1.formalSessionId, 'f1');

    reg.setLastModel({ provider: 'fake-b', model: 'same-model' });
    assert.deepEqual(reg.getLastModel(), { provider: 'fake-b', model: 'same-model' });
    reg.upsert('s2', { parentSessionId: 'p1', status: 'active' });
    assert.equal(reg.findActiveByParent('p1')?.sideSessionId, 's2');

    const ps = reg.setParentState('p1', {
      draft: 'hello',
      quotes: [{ id: 'q1', text: 'quoted', expanded: false }],
      pendingRequest: { requestId: 'req-1', text: 'hello' },
      promotedFormalId: 'f1',
      promotedTitle: '正式',
    });
    assert.equal(ps.draft, 'hello');
    assert.equal(ps.quotes[0].bytes, 6);
    assert.equal(reg.getParentState('p1')?.pendingRequest?.requestId, 'req-1');
    assert.throws(() => reg.setParentState('p1', { draft: 'a'.repeat(32 * 1024 + 1) }));
    assert.throws(() => reg.setParentState('p1', { quotes: [{ id: 'q2', text: 'b'.repeat(8 * 1024 + 1) }] }));
    assert.throws(() =>
      reg.setParentState('p1', {
        quotes: Array.from({ length: 51 }, (_, index) => ({ id: `q-${index}`, text: 'x' })),
      }),
    );
    reg.clearParentState('p1');
    assert.equal(reg.getParentState('p1'), null);

    reg.clear();
    assert.deepEqual(reg.list(), []);
    assert.equal(reg.getLastModel(), null);

    writeFileSync(filePath, '{not-valid-json', 'utf8');
    assert.throws(() => reg.load());
  });
});

test('getForParent / bindParent / discard / selectModel / promote 身份校验与防越权守卫', async () => {
  await withTempRoot(async (root) => {
    const archived = [];
    const sessions = new Map([
      ['parent-1', { header: { id: 'parent-1', isSeeded: false, agentPreset: 'standard', cwd: root }, events: [] }],
      ['parent-2', { header: { id: 'parent-2', isSeeded: false, agentPreset: 'standard', cwd: root }, events: [] }],
      ['side-1', {
        header: { id: 'side-1', isSeeded: false, origin: 'side', parentSession: 'parent-1', agentPreset: SIDE_CHAT_PRESET_ID, cwd: root },
        events: [],
      }],
      ['side-dup', {
        header: { id: 'side-dup', isSeeded: false, origin: 'side', agentPreset: SIDE_CHAT_PRESET_ID, cwd: root },
        events: [],
      }],
      ['side-2', {
        header: { id: 'side-2', isSeeded: false, origin: 'side', parentSession: 'parent-2', agentPreset: SIDE_CHAT_PRESET_ID, cwd: root },
        events: [
          { seq: 0, type: 'user/message', data: { id: 'u2', source: { kind: 'user', rpcId: 'r2' }, content: [{ type: 'text', text: 'q' }] } },
          { seq: 1, type: 'turn/end', data: {} },
        ],
      }],
      ['preset-only', {
        header: { id: 'preset-only', isSeeded: false, agentPreset: SIDE_CHAT_PRESET_ID, cwd: root },
        events: [
          { seq: 0, type: 'user/message', data: { id: 'u3', source: { kind: 'user', rpcId: 'r3' }, content: [{ type: 'text', text: 'q' }] } },
          { seq: 1, type: 'turn/end', data: {} },
        ],
      }],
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
            const src = sessions.get(sessionId);
            sessions.set(formalId, {
              header: { id: formalId, isSeeded: true, agentPreset: src.header.agentPreset, cwd: root },
              events: [...src.events, { seq: 2, type: 'session/end-seed', data: { inherited: true } }],
            });
            return { sessionId: formalId };
          },
          async rename({ title }) {
            return { title, seq: 3 };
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
      // 普通父会话绝不能通过 bindParent / selectModel / discard / promote
      const denyBindParent = await h.callRoute('bindParent', {
        parentSessionId: 'parent-2',
        sideSessionId: 'parent-1',
      });
      assert.equal(denyBindParent.ok, false);
      assert.equal(denyBindParent.error.code, 'side-chat/not-side-chat');

      const denySelectParent = await h.callRoute('selectModel', {
        sessionId: 'parent-1',
        provider: 'fake-b',
        model: 'same-model',
      });
      assert.equal(denySelectParent.ok, false);
      assert.equal(denySelectParent.error.code, 'side-chat/not-side-chat');

      const denyPromoteParent = await h.callRoute('promote', { sideSessionId: 'parent-1', title: '越权' });
      assert.equal(denyPromoteParent.ok, false);
      assert.equal(denyPromoteParent.error.code, 'side-chat/not-side-chat');
      assert.equal(archived.includes('parent-1'), false);

      // 只用了侧聊 preset、但没有 S2 origin: side 的普通会话也必须拒绝
      const denyPresetBind = await h.callRoute('bindParent', {
        parentSessionId: 'parent-2',
        sideSessionId: 'preset-only',
      });
      assert.equal(denyPresetBind.ok, false);
      assert.equal(denyPresetBind.error.code, 'side-chat/not-side-chat');
      const denyPresetSelect = await h.callRoute('selectModel', {
        sessionId: 'preset-only',
        provider: 'fake-b',
        model: 'same-model',
      });
      assert.equal(denyPresetSelect.ok, false);
      assert.equal(denyPresetSelect.error.code, 'side-chat/not-side-chat');
      const denyPresetPromote = await h.callRoute('promote', { sideSessionId: 'preset-only', title: '越权' });
      assert.equal(denyPresetPromote.ok, false);
      assert.equal(denyPresetPromote.error.code, 'side-chat/not-side-chat');
      assert.equal(archived.includes('preset-only'), false);

      const bound = await h.callRoute('bindParent', {
        parentSessionId: 'parent-1',
        sideSessionId: 'side-1',
        workspaceId: 'ws-1',
        title: '临时侧聊：测试',
      });
      assert.equal(bound.ok, true);
      assert.equal(bound.value.entry.parentSessionId, 'parent-1');
      const withModeAccess = h.services.xlinkSideChatModeAccess;
      assert.equal(await withModeAccess('side-1', () => 'allowed'), 'allowed');
      assert.equal(await withModeAccess('parent-1', () => assert.fail('父会话不能走侧聊权限入口')), null);
      assert.equal(await withModeAccess('preset-only', () => assert.fail('预设相同不代表是侧聊')), null);

      // 同一父会话已有活跃侧聊时，不得静默再绑第二条
      const denySecondBind = await h.callRoute('bindParent', {
        parentSessionId: 'parent-1',
        sideSessionId: 'side-dup',
      });
      assert.equal(denySecondBind.ok, false);
      assert.equal(denySecondBind.error.code, 'side-chat/active-exists');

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
      assert.equal(await withModeAccess('side-1', () => assert.fail('归档会话不能改模式')), null);

      const afterDiscard = await h.callRoute('getForParent', { parentSessionId: 'parent-1' });
      assert.equal(afterDiscard.value.active, null);
      assert.deepEqual(afterDiscard.value.lastModel, { provider: 'fake-b', model: 'same-model' });

      // 已转正的会话及其产出的正式会话，均不得被 discard 或二次作为侧聊 promote
      await h.callRoute('bindParent', { parentSessionId: 'parent-2', sideSessionId: 'side-2' });
      const promoted = await h.callRoute('promote', { sideSessionId: 'side-2', title: '已转正' });
      assert.equal(promoted.ok, true);
      const denyFormalDiscard = await h.callRoute('discard', { sideSessionId: 'side-2' });
      assert.equal(denyFormalDiscard.ok, false);
      assert.equal(denyFormalDiscard.error.code, 'side-chat/already-formal');

      const denyPromoteFormalTarget = await h.callRoute('promote', { sideSessionId: promoted.value.formalSessionId });
      assert.equal(denyPromoteFormalTarget.ok, false);
      assert.equal(denyPromoteFormalTarget.error.code, 'side-chat/already-formal');
    } finally {
      h.cleanup();
    }
  });
});

test('promoting/archived、seeded 孤儿、discarded 与 formal 缺失边界', async () => {
  await withTempRoot(async (root) => {
    const archived = ['side-promoting'];
    const sessions = new Map([
      ['parent-1', { header: { id: 'parent-1', isSeeded: false, agentPreset: 'standard', cwd: root }, events: [] }],
      ['parent-2', { header: { id: 'parent-2', isSeeded: false, agentPreset: 'standard', cwd: root }, events: [] }],
      ['side-promoting', {
        header: { id: 'side-promoting', isSeeded: false, origin: 'side', parentSession: 'parent-1', agentPreset: SIDE_CHAT_PRESET_ID, cwd: root },
        events: [{ seq: 0, type: 'user/message', data: { id: 'u1', source: { kind: 'user' }, content: [{ type: 'text', text: 'q' }] } }, { seq: 1, type: 'turn/end', data: {} }],
      }],
      ['side-seeded-orphan', {
        header: { id: 'side-seeded-orphan', isSeeded: true, origin: 'side', parentSession: 'parent-2', agentPreset: SIDE_CHAT_PRESET_ID, cwd: root },
        events: [],
      }],
      ['side-discarded', {
        header: { id: 'side-discarded', isSeeded: false, origin: 'side', parentSession: 'parent-4', agentPreset: SIDE_CHAT_PRESET_ID, cwd: root },
        events: [{ seq: 0, type: 'user/message', data: { id: 'u2', source: { kind: 'user' }, content: [{ type: 'text', text: 'q' }] } }, { seq: 1, type: 'turn/end', data: {} }],
      }],
      ['side-missing-formal', {
        header: { id: 'side-missing-formal', isSeeded: false, origin: 'side', parentSession: 'parent-3', agentPreset: SIDE_CHAT_PRESET_ID, cwd: root },
        events: [{ seq: 0, type: 'user/message', data: { id: 'u3', source: { kind: 'user' }, content: [{ type: 'text', text: 'q' }] } }, { seq: 1, type: 'turn/end', data: {} }],
      }],
    ]);

    const h = createHarness({
      dshHome: root,
      extraServices: {
        sessionController: {
          async resolveAgent(sessionId) {
            if (!sessions.has(sessionId)) return { error: { code: 'session/not-found', message: 'missing', details: { sessionId } } };
            return { agent: { id: sessionId, model: { select() {} } } };
          },
          async fork() { throw new Error('should not fork'); },
          async rename({ title }) { return { title, seq: 1 }; },
        },
        llm: {
          async isModelInCatalog() { return true; },
          async resolveCallConfig() {},
        },
        sessionQuery: {
          async listSessions() { return [...sessions.values()].map((s) => ({ header: s.header })); },
          async observeSession(sessionId) { const found = sessions.get(sessionId); return { header: found.header, events: found.events, [Symbol.dispose]() {} }; },
        },
        workspaceRegistry: {
          get archivedSessionIds() { return archived; },
          async archiveSession() { throw new Error('should not archive'); },
        },
      },
    });

    try {
      const reg = createSideChatRegistry({ filePath: resolveRegistryPath(process.env) });
      reg.upsert('side-promoting', { parentSessionId: 'parent-1', status: 'promoting', formalSessionId: 'formal-1' });
      reg.upsert('side-discarded', { parentSessionId: 'parent-4', status: 'discarded' });
      reg.upsert('side-missing-formal', { parentSessionId: 'parent-3', status: 'promoting', formalSessionId: 'missing-formal' });

      const active = await h.callRoute('getForParent', { parentSessionId: 'parent-1' });
      assert.equal(active.ok, true);
      assert.equal(active.value.active?.sideSessionId, 'side-promoting');
      assert.equal(active.value.active?.status, 'promoting');

      const send = await h.callRoute('send', {
        parentSessionId: 'parent-1',
        requestId: 'r1',
        content: [{ type: 'text', text: 'x' }],
        model: { provider: 'fake-b', model: 'same-model' },
      });
      assert.equal(send.ok, false);
      assert.equal(send.error.code, 'side-chat/promoting');

      const bind = await h.callRoute('bindParent', { parentSessionId: 'parent-1', sideSessionId: 'side-promoting' });
      assert.equal(bind.ok, false);
      assert.equal(bind.error.code, 'side-chat/promoting');

      const discard = await h.callRoute('discard', { sideSessionId: 'side-promoting' });
      assert.equal(discard.ok, false);
      assert.equal(discard.error.code, 'side-chat/promoting');

      const discarded = await h.callRoute('promote', { sideSessionId: 'side-discarded' });
      assert.equal(discarded.ok, false);
      assert.equal(discarded.error.code, 'side-chat/discarded');

      const missing = await h.callRoute('promote', { sideSessionId: 'side-missing-formal' });
      assert.equal(missing.ok, false);
      assert.equal(missing.error.code, 'side-chat/formal-missing');

      const orphan = await h.callRoute('getForParent', { parentSessionId: 'parent-2' });
      assert.equal(orphan.ok, true);
      assert.equal(orphan.value.active, null);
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
      sessionQuery: {
        async listSessions() {
          return [{ header: { id: 'side-1', isSeeded: false, origin: 'side', agentPreset: SIDE_CHAT_PRESET_ID } }];
        },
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

test('预设只给有权限服务的临时侧聊开放工作区工具，转正与普通会话保持各自范围', () => {
  const restrictCalls = [];
  const sections = [];
  const permissionWrites = [];
  let suppressed = 0;
  let definition;
  let onCreated;
  let permissionsAvailable = true;
  const services = {
    approval: {}, sandboxPolicy: {}, fs: { sandboxMode: 'workspace-write' }, shell: {},
    permissionPresets: {
      resolve: () => ({ sandbox: 'workspace-write', approval: 'ask' }),
      set: (session, value) => permissionWrites.push([session, value]),
    },
  };
  applyPreset({
    agentPresets: {
      register(value) { definition = value; },
      composedPreset(agentCtx) { return agentCtx.__preset; },
    },
    get: (key) => permissionsAvailable ? services[key] : undefined,
    effect(fn) { fn(); },
    on(event, fn) {
      assert.equal(event, 'agent/created');
      onCreated = fn;
    },
  });
  assert.equal(definition.id, SIDE_CHAT_PRESET_ID);
  assert.equal(definition.availability, 'hidden', '历史预设不得作为普通会话选项或默认模式');
  assert.ok(definition.plugins.some(({ name }) => name === '@deepseek-ai/dsh-tool-fs'));
  const create = (agentPreset, origin, permissionEvents = [], cwd = 'workspace') => {
    onCreated({
      agent: {
        session: { header: { agentPreset, origin, cwd }, snapshotEvents: () => permissionEvents },
        ctx: {
          __preset: agentPreset,
          tools: {
            getAll: () => ['read', 'write', 'memory_search', 'bash', 'pwsh'].map((name) => ({ name })),
            restrict(filter) { restrictCalls.push(filter.allow); },
          },
          systemPrompt: {
            section(section) { sections.push(section); },
            suppressRuntimeContext() { suppressed += 1; },
          },
        },
      },
    });
  };
  create(SIDE_CHAT_PRESET_ID, 'side');
  create(SIDE_CHAT_PRESET_ID, 'side', [{ type: 'permission/preset' }, { type: 'permission/preset' }]);
  create(SIDE_CHAT_PRESET_ID, 'side', [], '');
  create(SIDE_CHAT_PRESET_ID);
  create('standard');
  permissionsAvailable = false;
  create(SIDE_CHAT_PRESET_ID, 'side');
  assert.deepEqual(restrictCalls, [['read', 'write'], ['read', 'write'], [], [], []]);
  assert.deepEqual(permissionWrites.map(([, value]) => value), ['workspace-write']);
  assert.match(sections[0].text, /within the current session permissions/u);
  assert.match(sections.at(-1).text, /You have no tools/u);
  assert.equal(suppressed, 4);
});

test('promote 支持正常 fork 转正（传递最近 turn/end atSeq、拒绝运行中）、重复调用幂等，以及严格谱系/前缀回查', async () => {
  await withTempRoot(async (root) => {
    let forkCount = 0;
    const forkCalls = [];
    const archived = [];
    const renames = [];
    const formalSelections = [];
    const nextModel = { provider: 'fake-b', model: 'model-2', reasoningEffort: 'high' };
    let disposedCount = 0;
    let openObservations = 0;
    let runningState = true;
    let failSelectionWrite = true;

    const sessions = new Map([
      ['unrelated-seeded', {
        header: { id: 'unrelated-seeded', isSeeded: true, agentPreset: 'standard', cwd: root },
        events: [
          { seq: 0, type: 'user/message', data: { id: 'msg-anchor-1', source: { kind: 'user', rpcId: 'r1' }, content: [{ type: 'text', text: 'q1' }] } },
        ],
      }],
      ['side-empty', {
        header: { id: 'side-empty', isSeeded: false, origin: 'side', agentPreset: SIDE_CHAT_PRESET_ID, cwd: root },
        events: [
          { seq: 0, type: 'user/message', data: { id: 'msg-only', source: { kind: 'user', rpcId: 'r0' }, content: [{ type: 'text', text: 'q0' }] } },
        ],
      }],
      ['side-1', {
        header: { id: 'side-1', isSeeded: false, origin: 'side', parentSession: 'parent-1', agentPreset: SIDE_CHAT_PRESET_ID, cwd: root },
        events: [
          { seq: 0, type: 'user/message', data: { id: 'msg-anchor-1', source: { kind: 'user', rpcId: 'r1' }, content: [{ type: 'text', text: 'q1' }] } },
          { seq: 1, type: 'turn/end', data: { reason: { kind: 'stop' } } },
          { seq: 2, type: 'model/selection', data: nextModel },
          { seq: 3, type: 'turn/start', data: {} },
          { seq: 4, type: 'user/message', data: { id: 'msg-uncommitted-2', source: { kind: 'user', rpcId: 'r2' }, content: [{ type: 'text', text: 'q2-open' }] } },
        ],
      }],
    ]);

    const h = createHarness({
      dshHome: root,
      extraServices: {
        agents: {
          get(sessionId) {
            if (sessionId === 'side-1') return { id: 'side-1', status: runningState ? 'running' : 'idle' };
            return undefined;
          },
        },
        sessionController: {
          async resolveAgent(sessionId) {
            return { agent: { model: { select(model) {
              if (failSelectionWrite) throw new Error('转正选模写入中断');
              formalSelections.push({ sessionId, model });
            } } } };
          },
          async fork({ sessionId, atSeq }) {
            forkCount += 1;
            forkCalls.push({ sessionId, atSeq });
            const formalId = `formal-${forkCount}`;
            const src = sessions.get(sessionId);
            const prefix = src.events.filter((ev) => ev.seq <= (atSeq ?? Infinity));
            sessions.set(formalId, {
              header: { id: formalId, isSeeded: true, agentPreset: src.header.agentPreset, cwd: root },
              events: [...prefix, { seq: prefix.length, type: 'session/end-seed', data: { inherited: true } }],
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
      // 运行中禁止转正
      const denyRunning = await h.callRoute('promote', { sideSessionId: 'side-1', title: '正式标题' });
      assert.equal(denyRunning.ok, false);
      assert.equal(denyRunning.error.code, 'side-chat/session-running');
      assert.equal(forkCount, 0);

      // 无已完成 turn/end 禁止转正
      const denyEmpty = await h.callRoute('promote', { sideSessionId: 'side-empty', title: '空' });
      assert.equal(denyEmpty.ok, false);
      assert.equal(denyEmpty.error.code, 'session/fork-unavailable');

      runningState = false;
      const interrupted = await h.callRoute('promote', { sideSessionId: 'side-1', title: '正式标题' });
      assert.equal(interrupted.ok, false);
      assert.equal(forkCount, 1);
      assert.deepEqual(archived, []);
      failSelectionWrite = false;
      const first = await h.callRoute('promote', { sideSessionId: 'side-1', title: '正式标题' });
      assert.equal(first.ok, true);
      assert.equal(first.value.formalSessionId, 'formal-1');
      assert.equal(first.value.reused, true);
      assert.equal(forkCount, 1);
      // 显式传最近一次 turn/end 的 atSeq=1，未完成轮次不会被复制
      assert.deepEqual(forkCalls, [{ sessionId: 'side-1', atSeq: 1 }]);
      assert.equal(sessions.get('formal-1').events.some((e) => e.data?.id === 'msg-uncommitted-2'), false);
      assert.deepEqual(archived, ['side-1']);
      assert.equal(renames.length, 1);
      assert.deepEqual(formalSelections, [{ sessionId: 'formal-1', model: nextModel }]);

      // 重复调用 promote：直接命中登记表，不得二次 fork。
      await h.callRoute('saveDraft', { parentSessionId: 'parent-1', draft: '新侧聊草稿' });
      const second = await h.callRoute('promote', { sideSessionId: 'side-1', title: '过期标题' });
      assert.equal(second.ok, true);
      assert.equal(second.value.formalSessionId, 'formal-1');
      assert.equal(second.value.reused, true);
      assert.equal(second.value.alreadyFormal, true);
      assert.equal(forkCount, 1);
      assert.deepEqual(renames, [{ sessionId: 'formal-1', title: '正式标题' }]);
      assert.equal(formalSelections.length, 1);
      const parent = await h.callRoute('getForParent', { parentSessionId: 'parent-1' });
      assert.equal(parent.value.parentState.draft, '新侧聊草稿');

      // 模拟登记表丢失：清空登记表后再次 promote，不得误匹配 unrelated-seeded（不同 preset），应命中 formal-1。
      const cleared = await h.callRoute('registry', { action: 'clear' });
      assert.equal(cleared.ok, true);
      await h.callRoute('saveDraft', { parentSessionId: 'parent-1', draft: '登记表恢复后的新草稿' });
      const recovered = await h.callRoute('promote', { sideSessionId: 'side-1', title: '恢复时的过期标题' });
      assert.equal(recovered.ok, true);
      assert.equal(recovered.value.formalSessionId, 'formal-1');
      assert.equal(recovered.value.reused, true);
      assert.equal(renames.length, 1);
      const restored = await h.callRoute('getForParent', { parentSessionId: 'parent-1' });
      assert.equal(restored.value.parentState.draft, '登记表恢复后的新草稿');
      assert.equal(forkCount, 1);
      assert.equal(openObservations, 0, '所有 observeSession 租约必须释放');
      assert.ok(disposedCount > 0);
    } finally {
      h.cleanup();
    }
  });
});

test('registry clear 仅在探针/测试开关下开放', async () => {
  await withTempRoot(async (root) => {
    const h = createHarness({ dshHome: root, allowClear: false });
    try {
      const denied = await h.callRoute('registry', { action: 'clear' });
      assert.equal(denied.ok, false);
      assert.equal(denied.error.code, 'side-chat/clear-disabled');
    } finally {
      h.cleanup();
    }
  });
});

test('准备侧聊权限按工作区默认环境取主目录，兼容旧路径，失效时不借用父会话目录', async () => {
  await withTempRoot(async (root) => {
    const dir = mkdtempSync(join(root, '项目 目录-'));
    const file = join(root, '文件.txt');
    writeFileSync(file, '');
    const created = [];
    const workspaces = [
      { id: 'new', defaultEnvironmentId: 'env', sessionIds: ['implicit'] },
      { id: 'legacy', path: dir },
      { id: 'lost', defaultEnvironmentId: 'gone', path: root },
      { id: 'deleted', defaultEnvironmentId: 'removed' },
      { id: 'file', path: file },
    ];
    const h = createHarness({
      dshHome: root,
      extraServices: {
        sessions: { get: (id) => ({ header: { id, cwd: root } }) },
        permissionPresets: { set() {} },
        agentPresets: { mount() {} },
        agents: { create({ meta }) { created.push(meta.cwd); } },
        workspaceRegistry: {
          get: (id) => workspaces.find((ws) => ws.id === id),
          list: () => workspaces,
          environments: {
            mainDirectory(id) {
              if (id === 'gone') throw Object.assign(new Error('missing environment'), { code: 'ENVIRONMENT_UNKNOWN' });
              return id === 'env' ? dir : join(root, '已删除');
            },
          },
        },
      },
    });
    try {
      for (const workspaceId of ['new', undefined, 'legacy', 'lost', 'deleted', 'file']) {
        const result = await h.callRoute('getForParent', {
          parentSessionId: workspaceId ?? 'implicit', workspaceId, preparePermissions: true,
        });
        if (['lost', 'deleted', 'file'].includes(workspaceId)) {
          assert.equal(result.error?.code, 'side-chat/workspace-missing');
        } else {
          assert.equal(result.ok, true, result.error?.message);
        }
      }
      assert.deepEqual(created, [dir, dir, dir]);
    } finally {
      h.cleanup();
    }
  });
});

test('send 原生创建 S2 origin:side 会话、串行 selectModel+prompt、幂等防重发，并支持 saveDraft 与孤儿恢复', async () => {
  await withTempRoot(async (root) => {
    const sessions = new Map([
      ['parent-1', { header: { id: 'parent-1', isSeeded: false, agentPreset: 'standard', cwd: root }, events: [] }],
    ]);
    const liveAgents = new Map();
    const prompts = [];
    const renames = [];
    let defaultSaved = false;
    let createdAgentOptions = null;

    const h = createHarness({
      dshHome: root,
      extraServices: {
        agentPresets: {
          async resolve(id) { return { id }; },
          async mount() {},
          presetForSession(s) { return s?.header?.agentPreset; },
        },
        agentDefaultModel: {
          currentSelection() { return { provider: 'fake-a', model: 'm-default' }; },
          saveSelection() { defaultSaved = true; },
        },
        agents: {
          get(id) { return liveAgents.get(id); },
          async create({ sessionId, meta, agentOptions }) {
            createdAgentOptions = agentOptions;
            const events = [];
            sessions.set(sessionId, { header: { id: sessionId, isSeeded: false, ...meta }, events });
            const agent = {
              id: sessionId,
              status: 'idle',
              inbox: { nextTurn: [], nextStep: [] },
              model: {
                select(sel) {
                  events.push({ seq: events.length, type: 'model/selection', data: sel });
                },
              },
              session: { id: sessionId, header: { id: sessionId, ...meta } },
            };
            liveAgents.set(sessionId, agent);
            return { agent };
          },
        },
        llm: {
          async isModelInCatalog(provider, model) { return provider === 'fake-b' && model === 'same-model'; },
          async resolveCallConfig() {},
        },
        sessionQuery: {
          async listSessions() {
            return [...sessions.values()].map((s) => ({ header: s.header }));
          },
          async observeSession(sessionId) {
            const found = sessions.get(sessionId);
            if (!found) {
              const err = new Error('not found');
              err.code = 'SESSION_QUERY_SESSION_NOT_FOUND';
              throw err;
            }
            return { header: found.header, events: found.events, [Symbol.dispose]() {} };
          },
        },
        sessionController: {
          async resolveAgent(sessionId) {
            const agent = liveAgents.get(sessionId);
            if (!agent) return { error: { code: 'session/not-found', message: 'missing', details: { sessionId } } };
            return { agent };
          },
          async rename({ sessionId, title }) {
            renames.push({ sessionId, title });
            return { title, seq: 0 };
          },
          async prompt(req) {
            prompts.push(req);
            const rec = sessions.get(req.sessionId);
            rec.events.push({
              seq: rec.events.length,
              type: 'user/message',
              data: { id: `u-${prompts.length}`, source: { kind: 'user', rpcId: req.requestId }, content: req.content },
            });
            return { accepted: true };
          },
        },
        workspaceRegistry: {
          get archivedSessionIds() { return []; },
          list() { return [{ id: 'ws-1', path: root, sessionIds: ['parent-1'] }]; },
          get(id) { return id === 'ws-1' ? { id: 'ws-1', path: root } : undefined; },
        },
      },
    });

    try {
      const savedDraft = await h.callRoute('saveDraft', {
        parentSessionId: 'parent-1',
        draft: '待发送草稿',
        quotes: [{ id: 'q-1', text: '摘录文本' }],
        pendingRequest: { requestId: 'req-fixed-1', text: '完整提问' },
      });
      assert.equal(savedDraft.ok, true);
      assert.equal(savedDraft.value.parentState.draft, '待发送草稿');

      const send1 = await h.callRoute('send', {
        parentSessionId: 'parent-1',
        workspaceId: 'ws-1',
        requestId: 'req-fixed-1',
        content: [{ type: 'text', text: '完整提问' }],
        title: '首问标题',
        model: { provider: 'fake-b', model: 'same-model' },
      });
      assert.equal(send1.ok, true);
      assert.equal(send1.value.alreadyAdmitted, false);
      const sideId = send1.value.sideSessionId;
      const sideHeader = sessions.get(sideId)?.header;
      assert.equal(sideHeader?.origin, 'side');
      assert.equal(sideHeader?.parentSession, 'parent-1');
      assert.equal(sideHeader?.agentPreset, SIDE_CHAT_PRESET_ID);
      assert.equal(defaultSaved, false, 'send 不得写入 profile 默认');
      assert.equal(createdAgentOptions?.provider, 'fake-b', '创建侧聊应使用用户已选模型，而不是 profile 默认');
      assert.equal(createdAgentOptions?.model, 'same-model');
      assert.equal(renames.length, 1);
      assert.equal(renames[0].title, '临时侧聊：首问标题');
      assert.equal(prompts.length, 1);

      // 满额合法引用（3 × 8 KiB）+ 满额草稿（32 KiB）带包装标头仍应放行，不超过 58 KiB 兜底
      const wrappedFullPrompt = [
        `[引用材料 1]\n${'a'.repeat(8 * 1024)}\n[/引用材料]`,
        `[引用材料 2]\n${'b'.repeat(8 * 1024)}\n[/引用材料]`,
        `[引用材料 3]\n${'c'.repeat(8 * 1024)}\n[/引用材料]`,
        'd'.repeat(32 * 1024),
      ].join('\n\n');
      assert.ok(Buffer.byteLength(wrappedFullPrompt, 'utf8') <= MAX_SEND_BYTES);
      const sendFullWrapped = await h.callRoute('send', {
        parentSessionId: 'parent-1',
        sideSessionId: sideId,
        requestId: 'req-full-wrapped',
        content: [{ type: 'text', text: wrappedFullPrompt }],
        model: { provider: 'fake-b', model: 'same-model' },
      });
      assert.equal(sendFullWrapped.ok, true);
      assert.equal(prompts.length, 2);

      // 超过 58 KiB（含包装余量）的发送内容必须在 host 层拒绝，且不投递 prompt
      const oversized = await h.callRoute('send', {
        parentSessionId: 'parent-1',
        sideSessionId: sideId,
        requestId: 'req-oversized',
        content: [{ type: 'text', text: 'x'.repeat(MAX_SEND_BYTES + 1) }],
        model: { provider: 'fake-b', model: 'same-model' },
      });
      assert.equal(oversized.ok, false);
      assert.equal(oversized.error.code, 'side-chat/content-too-large');
      assert.equal(prompts.length, 2);

      // 显式传已删除/不存在的 workspaceId 时必须立即报错，即使父会话有 cwd 也不得回退
      sessions.set('parent-missing-ws', { header: { id: 'parent-missing-ws', isSeeded: false, agentPreset: 'standard', cwd: root }, events: [] });
      sessions.set('parent-nocwd', { header: { id: 'parent-nocwd', isSeeded: false, agentPreset: 'standard' }, events: [] });
      const missingWs = await h.callRoute('send', {
        parentSessionId: 'parent-missing-ws',
        workspaceId: 'ws-deleted',
        requestId: 'req-deleted-ws',
        content: [{ type: 'text', text: '无效工作区' }],
        model: { provider: 'fake-b', model: 'same-model' },
      });
      assert.equal(missingWs.ok, false);
      assert.equal(missingWs.error.code, 'side-chat/workspace-missing');

      // 无 workspace 且父会话本身缺少 cwd 时，按 design 保留未归类：创建不带 cwd 的侧聊
      const noCwdParent = await h.callRoute('send', {
        parentSessionId: 'parent-nocwd',
        requestId: 'req-nocwd-parent',
        content: [{ type: 'text', text: '缺 cwd 父会话' }],
        model: { provider: 'fake-b', model: 'same-model' },
      });
      assert.equal(noCwdParent.ok, true);
      assert.equal(sessions.get(noCwdParent.value.sideSessionId)?.header?.cwd, undefined);

      const attachment = await h.callRoute('send', {
        parentSessionId: 'parent-1',
        sideSessionId: sideId,
        requestId: 'req-attachment',
        content: [{ type: 'image', attachment: { id: 'img-1' } }],
        model: { provider: 'fake-b', model: 'same-model' },
      });
      assert.equal(attachment.ok, false);
      assert.equal(attachment.error.code, 'gateway/bad-request');
      assert.equal(prompts.length, 3);

      // 相同 requestId 重发必须走“先查后不重发”幂等返回
      const retrySame = await h.callRoute('send', {
        parentSessionId: 'parent-1',
        sideSessionId: sideId,
        requestId: 'req-fixed-1',
        content: [{ type: 'text', text: '完整提问' }],
        model: { provider: 'fake-b', model: 'same-model' },
      });
      assert.equal(retrySame.ok, true);
      assert.equal(retrySame.value.alreadyAdmitted, true);
      assert.equal(prompts.length, 3, '已接收的 requestId 禁止重复投递 prompt');

      // 登记表丢失后，getForParent 应按 origin==='side' && parentSession 自动恢复孤儿侧聊
      const cleared = await h.callRoute('registry', { action: 'clear' });
      assert.equal(cleared.ok, true);
      const recovered = await h.callRoute('getForParent', { parentSessionId: 'parent-1' });
      assert.equal(recovered.ok, true);
      assert.equal(recovered.value.active?.sideSessionId, sideId);

      const firstThread = '58d08cbe-43c9-4aa7-9a19-9f09e97f15c1';
      const secondThread = '58d08cbe-43c9-4aa7-9a19-9f09e97f15c2';
      const scope = (threadId) => ({ parentSessionId: 'parent-1', threadId });
      const sendThread = (threadId, requestId, text) => h.callRoute('send', {
        ...scope(threadId),
        requestId,
        content: [{ type: 'text', text }],
        title: text,
        model: { provider: 'fake-b', model: 'same-model' },
      });
      await h.callRoute('saveDraft', { ...scope(firstThread), draft: '第一条草稿' });
      await h.callRoute('saveDraft', {
        ...scope(secondThread), draft: '第二条草稿', quotes: [{ id: 'second', text: '第二条引用' }],
      });
      const [first, firstRetry] = await Promise.all([
        sendThread(firstThread, 'multi-1', '第一条侧聊'),
        sendThread(firstThread, 'multi-1', '第一条侧聊'),
      ]);
      assert.ok(first.ok && firstRetry.ok);
      assert.equal(first.value.sideSessionId, firstRetry.value.sideSessionId);
      assert.equal([first, firstRetry].filter((result) => result.value.alreadyAdmitted).length, 1);
      const secondDraft = await h.callRoute('getForParent', scope(secondThread));
      assert.equal(secondDraft.value.active, null);
      assert.equal(secondDraft.value.parentState.draft, '第二条草稿');
      assert.equal(secondDraft.value.parentState.quotes[0].text, '第二条引用');

      const second = await sendThread(secondThread, 'multi-2', '第二条侧聊');
      assert.ok(second.ok);
      const firstId = first.value.sideSessionId;
      const secondId = second.value.sideSessionId;
      assert.equal(new Set([sideId, firstId, secondId]).size, 3);
      assert.equal(sessions.get(secondId).header.parentSession, 'parent-1');
      assert.deepEqual(prompts.slice(-2).map((req) => [req.sessionId, req.content[0].text]), [
        [firstId, '第一条侧聊'], [secondId, '第二条侧聊'],
      ]);
      const denied = await h.callRoute('send', {
        ...scope(secondThread), sideSessionId: firstId, requestId: 'wrong-thread',
        content: [{ type: 'text', text: '不应发送' }], model: { provider: 'fake-b', model: 'same-model' },
      });
      assert.equal(denied.ok, false);
      const beforeLoss = await h.callRoute('listForParent', { parentSessionId: 'parent-1' });
      assert.deepEqual(new Set(beforeLoss.value.threads.map((item) => item.threadId)), new Set([null, firstThread, secondThread]));

      await h.callRoute('registry', { action: 'clear' });
      const afterLoss = await h.callRoute('listForParent', { parentSessionId: 'parent-1' });
      assert.deepEqual(new Set(afterLoss.value.threads.map((item) => item.threadId)), new Set([null, firstThread, secondThread]));
      const [foundFirst, foundSecond] = await Promise.all([
        h.callRoute('getForParent', scope(firstThread)),
        h.callRoute('getForParent', scope(secondThread)),
      ]);
      assert.equal(foundFirst.value.active.sideSessionId, firstId);
      assert.equal(foundSecond.value.active.sideSessionId, secondId);
    } finally {
      h.cleanup();
    }
  });
});

test('侧聊只 fork 未变化、空闲且由 Gemini 回复的父快照', async () => {
  await withTempRoot(async (root) => {
    const id = 'session-xlink-side-00000000-0000-4000-8000-000000000012';
    const events = [{ type: 'assistant/message', data: { message: { source: { provider: 'xlink-antigravity-native' } } } }];
    let seq = 3;
    const parent = { status: 'idle' };
    const h = createHarness({ dshHome: root, extraServices: {
      sessions: new Map(),
      agents: new Map([['parent', parent]]),
      sessionQuery: { readSurface: async () => ({ capturedThroughSeq: seq, events }) },
    } });
    try {
      createSideChatRegistry({ filePath: resolveRegistryPath() }).upsert(id, {
        parentSessionId: 'parent', status: 'active', parentContextSeq: 3,
      });
      const source = () => h.services.xlinkSideChatForkSource({ id });
      assert.equal(await source(), 'parent');
      parent.status = 'running';
      assert.equal(await source(), undefined);
      parent.status = 'idle';
      seq++;
      assert.equal(await source(), undefined);
      seq--;
      events.unshift({ type: 'assistant/message', data: { message: { source: { provider: 'dsh' } } } });
      assert.equal(await source(), undefined);
    } finally {
      h.cleanup();
    }
  });
});
