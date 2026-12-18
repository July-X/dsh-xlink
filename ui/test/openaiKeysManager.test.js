import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const src = (name) => readFileSync(fileURLToPath(new URL('../src/plugins/' + name, import.meta.url)), 'utf8');

test('壳插件页不再为 OpenAI API Key 保留独立操作按钮或打开流程', () => {
  const panel = src('PluginsPanel.vue');
  const app = readFileSync(fileURLToPath(new URL('../src/App.vue', import.meta.url)), 'utf8');
  assert.equal(existsSync(fileURLToPath(new URL('../src/plugins/OpenaiKeysManager.vue', import.meta.url))), false);
  assert.equal(existsSync(fileURLToPath(new URL('../src/plugins/openaiKeys.js', import.meta.url))), false);
  assert.doesNotMatch(panel, /OpenaiKeysManager|openaiKeysOpen|openaiKeysRequested|openAiKeys/);
  assert.doesNotMatch(panel, /openai-keys|openaiKeys|prepareOpenaiKeys|openOpenaiKeys|openaiKeysSetup|changeBuiltin/);
  assert.doesNotMatch(panel, /import \{[^}]*openHarnessWindow|'启用并配置'|'启动并打开'|'打开工作台'/);
  assert.match(panel, /@change="\(value\) => toggleBuiltin\(builtin\.id, value\)"/);
  assert.match(panel, /v-if="!builtin\.hasAccountCard && !builtin\.upstream && builtin\.id !== 'memory'" class="plugin-none">—<\/span>/);
  assert.doesNotMatch(app, /open-openai-keys-manager|openaiKeysRequested/);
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
