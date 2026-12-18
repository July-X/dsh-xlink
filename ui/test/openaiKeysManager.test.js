import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { runInNewContext } from 'node:vm';

const src = (name) => readFileSync(fileURLToPath(new URL('../src/plugins/' + name, import.meta.url)), 'utf8');

test('首次配置在同一个动作里启停；取消和停机失败不会启用，启动失败只重试启动', async () => {
  const storeSource = readFileSync(new URL('../src/store.js', import.meta.url), 'utf8');
  const start = storeSource.slice(storeSource.indexOf('export function startWorkbench'), storeSource.indexOf('export async function stopWorkbench')).replace('export ', '');
  const actions = src('openaiKeys.js');
  const prepareStart = actions.indexOf('export function prepareOpenaiKeys');
  const prepareEnd = actions.indexOf('\n}\n', prepareStart) + 3;
  const prepare = actions.slice(prepareStart, prepareEnd).replace('export ', '');
  const plugin = { id: 'openai-keys', requestedEnabled: false };
  const store = { view: { kernel: { running: false } }, starting: false };
  const calls = [];
  let running, confirmed, failure;
  const noop = () => {};
  const run = runInNewContext(start + prepare + 'prepareOpenaiKeys', {
    store,
    withLoading: (_key, task) => task(),
    withExclusive: (task) => task(),
    confirmDialog: async () => { calls.push('confirm'); return confirmed; },
    progress: { resetLog: noop, set: noop, hide: noop, fail: (message) => calls.push(message) },
    makeChannel: noop, clearLiveEvents: noop, setLastRunId: noop, toastSuccess: noop,
    toastActionError: noop, showLogs: noop, lastRunning: null,
    refreshAll: async () => { store.view.kernel.running = running; },
    invoke: async (command) => { calls.push(command); },
    ipcCall: async (command) => {
      calls.push(command);
      if (command === failure) throw new Error('操作失败');
      if (command === 'get_status') return { kernel: { running } };
      if (command === 'stop_kernel') running = false;
      if (command === 'start_kernel') return { running: running = true };
    },
    setBuiltinEnabled: async () => {
      calls.push('enable');
      if (failure === 'enable') throw new Error('操作失败');
      plugin.requestedEnabled = true;
    },
    loadBuiltinStatus: noop,
  });

  running = true;
  confirmed = false;
  assert.equal(await run(plugin), false);
  assert.deepEqual(calls.splice(0), ['get_status', 'confirm']);

  confirmed = true;
  failure = 'stop_kernel';
  assert.equal(await run(plugin), false);
  assert.deepEqual(calls.splice(0), ['get_status', 'confirm', 'stop_kernel', '停止工作台失败：操作失败']);
  assert.equal(plugin.requestedEnabled, false);

  failure = 'start_kernel';
  assert.equal(await run(plugin), false);
  assert.deepEqual(calls.splice(0), ['get_status', 'confirm', 'stop_kernel', 'enable', 'start_kernel', '启动失败：操作失败']);
  assert.equal(plugin.requestedEnabled, true);

  failure = undefined;
  assert.equal(await run(plugin), true);
  assert.deepEqual(calls.splice(0), ['start_kernel', 'resolve_harness_url']);
  assert.equal(await run(plugin), true);
  assert.deepEqual(calls.splice(0), []);

  plugin.requestedEnabled = false;
  running = false;
  failure = 'enable';
  assert.equal(await run(plugin), false);
  assert.deepEqual(calls.splice(0), ['get_status', 'enable', '启用插件失败：操作失败']);
  failure = undefined;
  assert.equal(await run(plugin), true);
  assert.deepEqual(calls, ['get_status', 'enable', 'start_kernel', 'resolve_harness_url']);
});

test('壳插件页只启用并唤起工作台设置，不再持有 OpenAI Key 管理弹窗', () => {
  const panel = src('PluginsPanel.vue');
  const actions = src('openaiKeys.js');
  const app = readFileSync(fileURLToPath(new URL('../src/App.vue', import.meta.url)), 'utf8');
  assert.equal(existsSync(fileURLToPath(new URL('../src/plugins/OpenaiKeysManager.vue', import.meta.url))), false);
  assert.doesNotMatch(panel, /OpenaiKeysManager|openaiKeysOpen|openaiKeysRequested/);
  assert.match(panel, /import \{ prepareOpenaiKeys \} from '\.\/openaiKeys\.js'/);
  assert.match(panel, /import \{ openHarnessWindow, store \} from '\.\.\/store\.js'/);
  assert.match(panel, /if \(await prepareOpenaiKeys\(builtin\)\) await openHarnessWindow\(\)/);
  assert.match(panel, /@click="openOpenaiKeys\(builtin\)"[^>]*>[^<]*启用并配置/);
  assert.match(panel, /store\.view\?\.kernel\?\.running \? '打开工作台'/);
  assert.doesNotMatch(app, /open-openai-keys-manager|openaiKeysRequested/);
  assert.doesNotMatch(actions, /invoke\(|openai_keys_rpc|localStorage|sessionStorage|setAdminKey|addKey|billing/);
  assert.doesNotMatch(actions, /open_openai_keys_manager/);
});

test('管理数据只由内核插件 Host 提供，完整管理动作与脱敏由插件客户端负责', () => {
  const client = readFileSync(fileURLToPath(new URL('../../plugins/openai-keys/client/client.js', import.meta.url)), 'utf8');
  const host = readFileSync(fileURLToPath(new URL('../../plugins/openai-keys/host/index.js', import.meta.url)), 'utf8');
  assert.match(client, /ROUTE = "\/api\/xlink-openai-keys"/);
  assert.match(client, /addAccount|renameAccount|removeAccount/);
  assert.match(client, /setAdminKey|clearAdminKey|restoreOriginal/);
  assert.doesNotMatch(client, /__TAURI__|open_openai_keys_manager/);
  assert.doesNotMatch(client, /localStorage|sessionStorage/);
  assert.match(host, /export function apply\(ctx\)/);
  assert.match(host, /createFetchHandler/);
  const commands = readFileSync(fileURLToPath(new URL('../../src-tauri/src/lib.rs', import.meta.url)), 'utf8');
  const permissions = readFileSync(fileURLToPath(new URL('../../src-tauri/permissions/app-commands.json', import.meta.url)), 'utf8');
  assert.doesNotMatch(commands, /open_openai_keys_manager|openai_keys_rpc/);
  assert.doesNotMatch(permissions, /open_openai_keys_manager|openai_keys_rpc/);
  assert.equal(existsSync(fileURLToPath(new URL('../../src-tauri/src/openai/keys_bridge.rs', import.meta.url))), false);
});
