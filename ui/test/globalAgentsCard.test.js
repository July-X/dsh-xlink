import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { computed, effectScope, reactive, ref, watch } from 'vue';

const component = readFileSync(new URL('../src/shell/GlobalAgentsCard.vue', import.meta.url), 'utf8');
const setup = component.slice(component.indexOf('<script setup>') + '<script setup>'.length, component.indexOf('</script>'))
  .replace(/^import .*;\n/gm, '');
const fixture = (text = 'A', revision = 'a') => ({ text, revision, exists: revision !== null, max_bytes: 16384, path: '/fixture/instructions/AGENTS.md', instances: [] });
function form(t, initial = fixture()) {
  const scope = effectScope(); t.after(() => scope.stop());
  const store = reactive({ activePanel: 'overview' });
  const calls = [];
  const mock = { value: initial, error: null, confirm: true, response: null };
  const run = new Function('computed', 'ref', 'watch', 'store', 'invoke', 'confirmDialog', 'toastError', 'toastSuccess', `${setup}\nreturn { view, draft, dirty, bytes, busy, error, detail, load, save, preview, resolve, copyToDraft }`);
  const f = scope.run(() => run(computed, ref, watch, store, async (name, args) => {
    calls.push([name, args]);
    if (mock.error) throw new Error(mock.error);
    if (mock.response) return mock.response(name, args);
    if (name === 'save_global_agents') { mock.value = fixture(args.text, 'b'); }
    return mock.value;
  }, async () => mock.confirm, () => {}, () => {}));
  return { ...f, calls, mock, store };
}

test('加载、预算、保存使用中央 revision 刚性比较而非提交路径', async (t) => {
  const f = form(t, fixture('', null)); await f.load();
  f.draft.value = '共同规则'; assert.equal(f.bytes.value, 12); assert.equal(f.dirty.value, true);
  await f.save(); assert.deepEqual(f.calls.at(-1), ['save_global_agents', { text: '共同规则', expectedRevision: null }]);
  assert.equal(f.view.value.revision, 'b'); assert.equal(f.dirty.value, false);
  f.draft.value = '中'.repeat(6000); const n = f.calls.length; await f.save(); assert.equal(f.calls.length, n);
});

test('陈旧版本失败保留草稿，不由后台或切页刷新覆盖，明确取消重新读取', async (t) => {
  const f = form(t); await f.load(); f.draft.value = 'draft'; f.mock.error = 'stale revision';
  await f.save(); assert.match(f.error.value, /stale revision/); assert.equal(f.draft.value, 'draft');
  f.mock.error = null; f.mock.value = fixture('other', 'other'); await f.load(); assert.equal(f.draft.value, 'draft');
  f.mock.confirm = false; await f.load(true); assert.equal(f.draft.value, 'draft');
  f.mock.confirm = true; await f.load(true); assert.equal(f.draft.value, 'other');
});

test('保存单飞；明确清空需要确认且空内容交给后台管理', async (t) => {
  const f = form(t); await f.load(); f.draft.value = '';
  f.mock.confirm = false; await f.save(); assert.equal(f.calls.length, 1);
  f.mock.confirm = true;
  let finish;
  f.mock.response = () => new Promise(r => { finish = r; });
  const pending = f.save(); await Promise.resolve(); await Promise.resolve();
  const second = f.save(); await Promise.resolve(); await Promise.resolve();
  assert.equal(f.calls.filter(([name]) => name === 'save_global_agents').length, 1);
  finish(fixture('', 'cleared')); await pending; await second;
  assert.equal(f.view.value.exists, true); assert.equal(f.draft.value, '');
});

test('冲突预览只传合法实例 ID，确认基于两个摘要并保留未保存全局草稿', async (t) => {
  const f = form(t); await f.load(); f.draft.value = 'unsaved';
  const row = { family: 'dsh', id: 'sample' };
  f.mock.response = (name) => name === 'preview_global_agents' ? { text: 'native-only', revision: 'a', file_digest: 'local-digest', choices: ['keep_local'] } : { ...fixture(), instances: [{ ...row, status: 'pending' }] };
  await f.preview(row);
  assert.deepEqual(f.calls.at(-1), ['preview_global_agents', row]);
  await f.resolve('keep_local');
  assert.deepEqual(f.calls.at(-1), ['resolve_global_agents_conflict', { ...row, mode: 'keep_local', expectedRevision: 'a', expectedFileDigest: 'local-digest' }]);
  assert.equal(f.draft.value, 'unsaved'); assert.equal(f.detail.value, null); assert.equal(f.view.value.instances[0].status, 'pending');
});

test('设置页挂载一张全局规则卡，运行中状态没有强制停止动作', () => {
  const panel = readFileSync(new URL('../src/shell/SettingsPanel.vue', import.meta.url), 'utf8');
  assert.equal((panel.match(/<GlobalAgentsCard\s*\/>/g)||[]).length, 1);
  assert.doesNotMatch(setup, /invoke\(['"](?:stop_|restart_)/);
  assert.match(component, /已同步文件/); assert.match(component, /旧会话可能仍使用旧规则/);
  assert.match(component, /view\?\.problem/); assert.match(component, /已超出/);
});
