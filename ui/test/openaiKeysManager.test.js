import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const src = (name) => readFileSync(fileURLToPath(new URL('../src/plugins/' + name, import.meta.url)), 'utf8');

test('OpenAI Key 的组织/Key/Admin 管理入口在壳插件页', () => {
  const panel = src('PluginsPanel.vue');
  assert.match(panel, /import OpenaiKeysManager from '\.\/OpenaiKeysManager\.vue'/);
  assert.match(panel, /<OpenaiKeysManager v-model="openaiKeysOpen" \/>/);
  assert.match(panel, /builtin\.id === 'openai-keys'/);
  assert.match(panel, /openaiKeysOpen = true/);
});

test('管理对话框先添加组织，再绑定对话 Key，最后才提示 Admin key 和用量', () => {
  const dialog = src('OpenaiKeysManager.vue');
  const org = dialog.indexOf('>添加组织</el-button>');
  const key = dialog.indexOf('绑定 Key');
  const admin = dialog.indexOf('Admin key（可选');
  const billing = dialog.indexOf('Credit grants 余额');
  assert.ok(org >= 0 && key > org, '组织入口必须早于对话 Key 绑定');
  assert.ok(admin > key, 'Admin key 必须在对话 Key 之后出现');
  assert.ok(billing > admin, '账单说明必须在管理区末尾');
  assert.match(dialog, /v-if="accountKeys\(account\.id\)\.length > 0"/);
  assert.match(dialog, /addOpenaiKey\(/);
  assert.match(dialog, /setOpenaiAdminKey\(/);
  assert.match(dialog, /loadOpenaiBilling\(/);
});

test('管理动作只经 Tauri 的 openai_keys_rpc，不在前端存 Key', () => {
  const actions = src('openaiKeys.js');
  assert.match(actions, /invoke\('openai_keys_rpc'/);
  assert.match(actions, /rpc\('addAccount'/);
  assert.match(actions, /rpc\('addKey'/);
  assert.match(actions, /rpc\('setAdminKey'/);
  assert.doesNotMatch(actions, /localStorage/);
  assert.doesNotMatch(actions, /sessionStorage/);
});
