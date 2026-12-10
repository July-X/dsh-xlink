// 工作台客户端半边：把「有没有可用模型」报给壳，并在壳点「去设置」时把设置面板
// 开到「模型」页。只传状态和待办序号，不带凭据、模型名或会话内容。
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import test from 'node:test';

const source = readFileSync(new URL('../client/client.js', import.meta.url), 'utf8');

const emptyCatalog = { ok: true, value: { groups: [] } };
const filledCatalog = { ok: true, value: { groups: [{ models: [{ id: 'gpt-5' }] }] } };

function fixture({ catalog = () => emptyCatalog, pending = false, ready = true, withoutBridge = false, onReport } = {}) {
  let api;
  let dispose;
  let sequence = 1;
  let request = pending ? sequence : null;
  let readGate;
  const calls = [];
  const opened = [];
  const events = new Map();
  const listeners = new Map();
  const slotListeners = new Map();
  const slots = new Set(ready ? ['sidebar.settings', 'settings.section'] : []);
  const window = {
    __ModuleLoader__: { load(module) { api = module.factory(); } },
    __TAURI_INTERNALS__: withoutBridge ? undefined : {
      async invoke(command, args) {
        calls.push([command, args]);
        if (command === 'model_setup_state') return onReport?.(args.configured);
        if (command === 'model_settings_request') {
          if (args?.handled === request) request = null;
          const result = request;
          const gate = args?.handled === undefined ? readGate : null;
          if (gate) { readGate = undefined; await gate.promise; }
          return result;
        }
        throw new Error('unexpected command ' + command);
      },
    },
    addEventListener(name, callback) { events.set(name, callback); },
    removeEventListener(name) { events.delete(name); },
  };
  const ctx = {
    slots: {
      subscribe(name, callback) {
        slotListeners.set(name, callback);
        return () => slotListeners.delete(name);
      },
      entriesOfSlot(name) {
        if (!slots.has(name)) return [];
        if (name === 'settings.section') return [{ options: { id: 'models' } }];
        if (name !== 'sidebar.settings') return [];
        return [{
          options: {
            store: {
              create: () => ({ actions: { openSection: (id) => opened.push(id) } }),
            },
          },
        }];
      },
    },
    remote: {
      models: { catalog },
      $on(event, callback) {
        listeners.set(event, callback);
        return () => listeners.delete(event);
      },
    },
    on(name, callback) {
      assert.equal(name, 'dispose');
      dispose = callback;
    },
  };
  vm.runInNewContext(source, { window, console: { warn() {}, error() {} } });
  api.apply(ctx);
  return {
    calls,
    opened,
    events,
    listeners,
    reports: () => calls.filter(([command]) => command === 'model_setup_state').map(([, args]) => args.configured),
    ack: () => calls.filter(([command, args]) => command === 'model_settings_request' && args?.handled).map(([, args]) => args.handled),
    dispose: () => dispose?.(),
    registerSlot(name) { slots.add(name); slotListeners.get(name)?.(); },
    unregisterSlot(name) { slots.delete(name); slotListeners.get(name)?.(); },
    delayNextRequest() { readGate = Promise.withResolvers(); return readGate.resolve; },
    requestOpen() { request = ++sequence; },
    async settle() {
      for (let i = 0; i < 5; i += 1) await new Promise((resolve) => setImmediate(resolve));
    },
  };
}

test('模型目录为空时上报「还没有模型」，有模型时上报相反的结论', async () => {
  const empty = fixture();
  await empty.settle();
  assert.deepEqual(empty.reports(), [false]);

  const filled = fixture({ catalog: () => filledCatalog });
  await filled.settle();
  assert.deepEqual(filled.reports(), [true]);
});

test('冷启动等模型设置入口就绪，目录读取失败也能打开并确认', async () => {
  const f = fixture({ pending: true, ready: false, catalog() { throw new Error('catalog unavailable'); } });
  f.registerSlot('sidebar.settings');
  await f.settle();
  assert.deepEqual(f.opened, []);
  assert.deepEqual(f.ack(), []);

  f.registerSlot('settings.section');
  await f.settle();
  assert.deepEqual(f.opened, ['models']);
  assert.deepEqual(f.ack(), [1]);
  assert.deepEqual(f.reports(), []);
});

test('壳把「打开模型页」的意图派进页面时直接落到「模型」页', async () => {
  const f = fixture();
  await f.settle();
  assert.deepEqual(f.opened, []);
  f.requestOpen();
  f.events.get('dsh-xlink-open-model-settings')?.({});
  f.events.get('dsh-xlink-open-model-settings')?.({});
  await f.settle();
  assert.deepEqual(f.opened, ['models']);
  assert.deepEqual(f.ack(), [2]);
  assert.deepEqual(f.reports(), [false]);
});

test('读取待办期间设置入口卸载仍保留请求，重新挂载才打开一次', async () => {
  const f = fixture({ pending: true, ready: false });
  const release = f.delayNextRequest();
  f.registerSlot('settings.section');
  f.registerSlot('sidebar.settings');
  f.unregisterSlot('sidebar.settings');
  release();
  await f.settle();
  assert.deepEqual(f.opened, []);
  assert.deepEqual(f.ack(), []);

  f.registerSlot('sidebar.settings');
  await f.settle();
  f.unregisterSlot('sidebar.settings');
  f.registerSlot('sidebar.settings');
  await f.settle();
  assert.deepEqual(f.opened, ['models']);
  assert.deepEqual(f.ack(), [1]);
});

test('空回包在途时收到壳事件，继续读取新待办', async () => {
  const f = fixture({ ready: false });
  const release = f.delayNextRequest();
  f.registerSlot('sidebar.settings');
  f.registerSlot('settings.section');
  f.requestOpen();
  f.events.get('dsh-xlink-open-model-settings')();
  release();
  await f.settle();
  assert.deepEqual(f.opened, ['models']);
  assert.deepEqual(f.ack(), [2]);
});

test('没有壳（内核直起的 web 端）时不报错，「打开模型页」那一半照旧能用', async () => {
  const f = fixture({ withoutBridge: true });
  await f.settle();
  assert.equal(f.calls.length, 0);
  f.events.get('dsh-xlink-open-model-settings')?.({});
  await f.settle();
  assert.deepEqual(f.opened, ['models']);
});

test('内核改了模型配置后重算结论', async () => {
  const f = fixture();
  await f.settle();
  f.listeners.get('llm/models-updated')?.();
  await f.settle();
  assert.deepEqual(f.reports(), [false, false]);
});

test('晚到的旧目录不能覆盖后一次查询', async () => {
  const old = Promise.withResolvers();
  let reads = 0;
  const f = fixture({ catalog: () => reads++ === 0 ? old.promise : filledCatalog });
  f.listeners.get('llm/models-updated')();
  await f.settle();
  assert.deepEqual(f.reports(), [true]);
  old.resolve(emptyCatalog);
  await f.settle();
  assert.deepEqual(f.reports(), [true]);
});

test('新的状态上报等上一次写入结束', async () => {
  const old = Promise.withResolvers();
  let reads = 0;
  const f = fixture({
    catalog: () => reads++ === 0 ? emptyCatalog : filledCatalog,
    onReport: (configured) => configured ? undefined : old.promise,
  });
  await f.settle();
  assert.deepEqual(f.reports(), [false]);
  f.listeners.get('llm/models-updated')();
  await f.settle();
  assert.deepEqual(f.reports(), [false]);
  old.resolve();
  await f.settle();
  assert.deepEqual(f.reports(), [false, true]);
});
