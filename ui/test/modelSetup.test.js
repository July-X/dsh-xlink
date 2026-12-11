// 「还没配置模型」的引导：概览页在「一个模型都没有」时给出分步指路，按钮把工作台
// 打开并落到「模型」页。判据来自工作台上报，壳这一侧不猜。
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';

let invoke = async () => ({ configured: false, pending: false });
let handlers = new Map();
globalThis.window = {
  __TAURI__: {
    core: { invoke: (...args) => invoke(...args) },
    event: {
      listen: (name, handler) => {
        handlers.set(name, handler);
        return Promise.resolve(() => handlers.delete(name));
      },
    },
  },
};
globalThis.document = { createElement: () => ({}), body: { classList: { toggle() {} } } };

const { modelSetup, refreshModelSetup, followModelSetup, openModelSettings, shouldShowModelSetup } =
  await import('../src/modelSetup.js');

const overview = readFileSync(new URL('../src/shell/OverviewPanel.vue', import.meta.url), 'utf8');

test('概览页读工作台上报的结论：没有模型才显示引导', async () => {
  invoke = async () => ({ configured: true, pending: false });
  await refreshModelSetup();
  assert.equal(modelSetup.configured, true);

  invoke = async () => ({ configured: false, pending: false });
  await refreshModelSetup();
  assert.equal(modelSetup.configured, false);
});

test('工作台改了模型配置后实时上报，概览页跟着收起引导', async () => {
  invoke = async () => ({ configured: false, pending: false });
  const stop = followModelSetup();
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(modelSetup.configured, false);

  handlers.get('model-setup-state')?.({ payload: { configured: true } });
  assert.equal(modelSetup.configured, true);
  stop();
});

test('实时上报不会被晚到的首屏读数覆盖', async () => {
  const old = Promise.withResolvers();
  const started = Promise.withResolvers();
  invoke = () => { started.resolve(); return old.promise; };
  const stop = followModelSetup();
  await started.promise;
  handlers.get('model-setup-state')({ payload: { configured: true } });
  old.resolve({ configured: false });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(modelSetup.configured, true);
  stop();
});

test('「去设置」把意图交给原生侧，由它打开工作台的模型页', async () => {
  const calls = [];
  invoke = async (command) => {
    calls.push(command);
    return { configured: false, pending: false };
  };
  await openModelSettings();
  assert.deepEqual(calls, ['open_model_settings']);
});

test('读取失败与「真的没配」分开：状态标成读不到，判据仍按「还没配」', async () => {
  invoke = async () => ({ configured: false, pending: false });
  await refreshModelSetup();
  assert.equal(modelSetup.configured, false);

  invoke = async () => {
    throw new Error('读不到模型状态');
  };
  await refreshModelSetup();
  assert.equal(modelSetup.failed, true, '要标出这次没读到');
  assert.equal(modelSetup.configured, false, '读失败时保留上一次已知状态');
  assert.equal(shouldShowModelSetup(modelSetup.configured), true, '判据仍按「还没配」处理');

  invoke = async () => ({ configured: true, pending: false });
  await refreshModelSetup();
  assert.equal(modelSetup.failed, false, '读到之后不再是读不到');
  assert.equal(modelSetup.configured, true);
});

test('显示判据：没配过模型就显示，配过之后不再出现', () => {
  assert.equal(shouldShowModelSetup(null), true, '工作台从没报过时按「还没配」处理');
  assert.equal(shouldShowModelSetup(false), true, '确认一个模型都没有时显示');
  assert.equal(shouldShowModelSetup(true), false, '配过模型之后不再出现');
});

test('概览页的引导写清当前设置页的真实路径', () => {
  const start = overview.indexOf('v-if="showModelSetup"');
  assert.ok(start !== -1, '概览页模板里没有这条引导');
  const guide = overview.slice(start, start + 1400);
  assert.match(guide, /showModelSetup/);
  assert.match(guide, /「设置」/);
  assert.match(guide, /「模型」/);
  assert.match(guide, /「第三方模型提供商」/);
  assert.match(guide, /openai/);
  assert.match(guide, /API 密钥/);
  assert.match(guide, /「保存」/);
  assert.match(guide, /去设置/);
  // 旧文案里多出的「添加模型提供商」一步在当前设置页已经不存在。
  assert.doesNotMatch(guide, /添加模型提供商/);
});

test('引导只在没装内核时不出现：装内核那条引导优先', () => {
  assert.match(overview, /const showModelSetup = computed\([\s\S]*?!noKernel\.value/);
});

test('概览页要分得清「读不到状态」和「确认没配」', () => {
  assert.match(overview, /modelSetup\.failed/, '概览页要按读取结果换说法');
  assert.match(overview, /读不到模型状态/);
});
