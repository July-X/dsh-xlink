// 工作台客户端半边：把「有没有可用模型」报给壳，并在壳点「去设置」时把设置面板
// 开到「模型」页。两个方向都只传一个布尔值，不带凭据、模型名或会话内容。
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import test from 'node:test';

const source = readFileSync(new URL('../client/client.js', import.meta.url), 'utf8');

function fixture({ catalog, pending = false, failCatalog = false, withoutBridge = false } = {}) {
  let api;
  let dispose;
  // 壳那边的待办：上报一次就被消费掉（真实的 model_setup_state 是 swap(false)）。
  const shell = { pending };
  const calls = [];
  const opened = [];
  const events = new Map();
  const listeners = new Map();
  const window = {
    __ModuleLoader__: { load(module) { api = module.factory(); } },
    __TAURI_INTERNALS__: withoutBridge ? undefined : {
      async invoke(command, args) {
        calls.push([command, args]);
        if (command === 'model_setup_state') {
          const taken = shell.pending;
          shell.pending = false;
          return taken;
        }
        throw new Error('unexpected command ' + command);
      },
    },
    addEventListener(name, callback) { events.set(name, callback); },
    removeEventListener(name) { events.delete(name); },
  };
  const ctx = {
    slots: {
      entriesOfSlot(name) {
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
      models: {
        async catalog() {
          if (failCatalog) throw new Error('catalog unavailable');
          return catalog ?? { ok: true, value: { groups: [] } };
        },
      },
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
    dispose: () => dispose?.(),
    setPending(value) { shell.pending = value; },
    async settle() {
      for (let i = 0; i < 5; i += 1) await new Promise((resolve) => setImmediate(resolve));
    },
  };
}

test('模型目录为空时上报「还没有模型」，有模型时上报相反的结论', async () => {
  const empty = fixture();
  await empty.settle();
  assert.equal(empty.calls.at(-1)[0], 'model_setup_state');
  assert.equal(empty.calls.at(-1)[1].configured, false);

  const filled = fixture({
    catalog: { ok: true, value: { groups: [{ id: 'openai', models: [{ id: 'gpt-5' }] }] } },
  });
  await filled.settle();
  assert.equal(filled.calls.at(-1)[0], 'model_setup_state');
  assert.equal(filled.calls.at(-1)[1].configured, true);
});

test('读不出模型目录时不上报：读不出来不等于「没有模型」', async () => {
  const f = fixture({ failCatalog: true });
  await f.settle();
  assert.equal(f.calls.length, 0);
});

test('壳点了「去设置」时把设置面板开到「模型」页', async () => {
  const f = fixture({ pending: true });
  await f.settle();
  assert.deepEqual(f.opened, ['models']);
});

test('壳把「打开模型页」的意图派进页面时直接落到「模型」页', async () => {
  const f = fixture();
  await f.settle();
  assert.deepEqual(f.opened, []);
  f.events.get('dsh-xlink-open-model-settings')?.({});
  await f.settle();
  assert.deepEqual(f.opened, ['models']);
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
  assert.equal(f.calls.at(-1)[0], 'model_setup_state');
  assert.equal(f.calls.at(-1)[1].configured, false);
  f.listeners.get('llm/models-updated')?.();
  await f.settle();
  assert.equal(f.calls.filter(([command]) => command === 'model_setup_state').length, 2);
});
