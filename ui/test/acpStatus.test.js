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

const { acpStore, loadAcpStatus, refreshAcpSettings, loadPreset, recoverPreset, setPresetEnabled } = await import('../src/acp/acp.js');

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

test('Gemini 预设损坏时用 recover 动作保留原件并回填，读取失败时清除旧快照', async (t) => {
  const calls = [];
  let preferences = {
    role: '旧角色', recallMemory: true, goalTool: false, workspaceRead: true, workspaceSearch: false, enabled: true,
  };
  let readError = false;
  t.mock.method(window.__TAURI__.core, 'invoke', async (command, args) => {
    calls.push([command, args]);
    if (command === 'acp_save_preset') {
      assert.deepEqual(args, {
        preferences: {
          role: '旧角色', recallMemory: true, goalTool: false, workspaceRead: true, workspaceSearch: false,
        },
        recover: true,
      });
      preferences = { ...preferences, ...args.preferences, warning: '损坏的原预设已保留在 /tmp/backup' };
    }
    if (readError) throw new Error('测试读取失败');
    return preferences;
  });
  await loadPreset();
  assert.deepEqual(acpStore.preset, preferences);
  assert.equal(await recoverPreset(), true);
  assert.equal(acpStore.preset.warning, '损坏的原预设已保留在 /tmp/backup');
  readError = true;
  await loadPreset();
  assert.equal(acpStore.preset, null);
  assert.match(acpStore.presetError, /测试读取失败/);
  assert.deepEqual(calls.map(([command]) => command), ['acp_get_preset', 'acp_save_preset', 'acp_get_preset']);
});

test('启用开关只提交 enabled，失败时保持原状态供开关回滚', async (t) => {
  const before = { enabled: true, role: '保留角色', workspaceSearch: true };
  const next = { ...before, enabled: false };
  acpStore.preset = before;
  acpStore.presetError = '';
  let failing = true;
  const calls = [];
  t.mock.method(window.__TAURI__.core, 'invoke', async (command, args) => {
    calls.push([command, args]);
    assert.deepEqual([command, args], ['acp_set_preset_enabled', { enabled: false }]);
    if (failing) throw new Error('磁盘只读');
    return next;
  });

  assert.equal(await setPresetEnabled(false), false);
  assert.deepEqual(acpStore.preset, before, '失败不能乐观改写 store，开关按真值弹回');
  failing = false;
  assert.equal(await setPresetEnabled(false), true);
  assert.deepEqual(acpStore.preset, next, '成功后回填后端返回的视图');
  assert.deepEqual(calls, [
    ['acp_set_preset_enabled', { enabled: false }],
    ['acp_set_preset_enabled', { enabled: false }],
  ]);
});
