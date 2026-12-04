// ACP 设置页状态：进入设置只为已确认的 CLI 补做握手，没确认过就不替用户运行 agy。
// 这两条失效时不报错：症状分别是「重启后 CLI 一直显示未检测」与「只是打开设置就拉起子进程」。
import assert from 'node:assert/strict';
import test from 'node:test';

globalThis.window = {
  __TAURI__: {
    core: { invoke: async () => null, Channel: class {} },
    event: { listen: async () => () => {} },
  },
  navigator: { userAgent: "node" },
  addEventListener() {},
  removeEventListener() {},
};
Object.defineProperty(globalThis, "navigator", {
  value: { userAgent: "node" },
  configurable: true,
});

const { acpStore, loadAcpStatus, refreshAcpSettings, loadPreset, savePreset } = await import('../src/acp/acp.js');

test('冷启动只读取状态，进入设置只为已确认的路径补做握手', async (t) => {
  let status = { state: 'unchecked', cliPath: '/installed/agy', cliVersion: '1.5.21' };
  const calls = [];
  t.mock.method(window.__TAURI__.core, 'invoke', async (command, args) => {
    calls.push(command);
    if (command === 'acp_check') {
      assert.equal(args.confirmedPath, null);
      status = { ...status, state: 'ready' };
    }
    return status;
  });
  await loadAcpStatus();
  assert.deepEqual(calls, ['acp_status']);
  calls.length = 0;
  await refreshAcpSettings();
  assert.deepEqual(calls, ['acp_status', 'acp_check']);
  assert.equal(acpStore.status.state, 'ready');
});

test('没确认过 CLI 时进入设置不检测，也不运行 agy', async (t) => {
  let status = { state: 'missing', cliPath: null };
  const calls = [];
  t.mock.method(window.__TAURI__.core, 'invoke', async (command) => {
    calls.push(command);
    if (command === 'acp_status') status = { state: 'detected', candidatePath: '/installed/agy', cliPath: null };
    return status;
  });
  await refreshAcpSettings();
  assert.deepEqual(calls, ['acp_status']);
  assert.equal(acpStore.status.state, 'detected');
  assert.equal(acpStore.status.candidatePath, '/installed/agy');
});

test('Gemini 预设使用后端保存值，读取失败时清除旧快照', async (t) => {
  const calls = [];
  let preferences = { role: '旧角色', recallMemory: true };
  let readError = false;
  t.mock.method(window.__TAURI__.core, 'invoke', async (command, args) => {
    calls.push(command);
    if (command === 'acp_save_preset') {
      assert.deepEqual(args, { preferences: { role: '  ', recallMemory: false } });
      preferences = { role: '', recallMemory: false };
    }
    if (readError) throw new Error('测试读取失败');
    return preferences;
  });
  await loadPreset();
  assert.deepEqual(acpStore.preset, preferences);
  await savePreset({ role: '  ', recallMemory: false });
  assert.deepEqual(acpStore.preset, { role: '', recallMemory: false });
  readError = true;
  await loadPreset();
  assert.equal(acpStore.preset, null);
  assert.match(acpStore.presetError, /测试读取失败/);
  assert.deepEqual(calls, ['acp_get_preset', 'acp_save_preset', 'acp_get_preset']);
});
