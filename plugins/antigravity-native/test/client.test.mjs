import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import test from 'node:test';

const SOURCE = readFileSync(new URL('../client/client.js', import.meta.url), 'utf8');
const PRESET = 'xlink-antigravity-native';
const SLOT = 'conversation.input.right';

function loadClient(fetchImpl) {
  let loaded = null;
  const react = {
    createElement: (type, props, ...children) => ({ type, props, children }),
    useState: (init) => [typeof init === 'function' ? init() : init, () => {}],
  };
  const sandbox = {
    fetch: fetchImpl,
    window: { __ModuleLoader__: { load(entry) { loaded = entry; } } },
  };
  sandbox.globalThis = sandbox;
  runInNewContext(SOURCE, sandbox);
  assert.ok(loaded && loaded.id === PRESET, '必须向 __ModuleLoader__ 注册');
  return loaded.factory((id) => {
    if (id === 'react') return react;
    throw new Error(`unexpected require(${id})`);
  });
}

function mount(mod) {
  const registered = [];
  const ctx = {
    effect: (fn) => fn(),
    slots: {
      inject: (name, fn) => {
        assert.equal(name, SLOT);
        return fn();
      },
      register: (options, component) => { registered.push({ options, component }); },
    },
  };
  mod.apply(ctx);
  assert.equal(registered.length, 1, '只注册一个槽');
  return registered[0];
}

test('模型选择器只对专属预设显示，并把会话 id 传下去', () => {
  const { options, component } = mount(loadClient());
  assert.equal(options.name, SLOT);
  assert.equal(options.id, PRESET);
  const useSession = () => false;
  assert.equal(component({ sessionId: 's1', useProjection: () => 'other', useSession }), null);
  const element = component({ sessionId: 's1', useProjection: () => PRESET, useSession });
  assert.equal(element.props.sessionId, 's1');
  assert.equal(element.props.useSession, useSession);
});

test('按钮向内核 exact route 发送 sessionId 与 action', async () => {
  const calls = [];
  const mod = loadClient(async (url, init) => {
    calls.push({ url, body: JSON.parse(init.body) });
    return { ok: true, json: async () => ({ models: [{ id: 'fast', name: 'Fast' }], selected: null }) };
  });
  const { component } = mount(mod);
  const element = component({ sessionId: 's1', useProjection: () => PRESET, useSession: () => false });
  const tree = element.type({ sessionId: 's1', useSession: (select) => select({ running: false, pendingSubmissions: [] }) });
  const button = tree.children[0];
  assert.equal(button.children[0], '加载 Gemini 模型');
  await button.props.onClick();
  assert.deepEqual(calls, [{ url: '/api/xlink-antigravity-models', body: { sessionId: 's1', action: 'models' } }]);
});
