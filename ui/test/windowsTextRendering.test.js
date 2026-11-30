import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import assert from 'node:assert/strict';

test('Windows preference defaults off, persists, and applies only to owned surfaces', async () => {
  const storage = new Map();
  const events = [];
  const listeners = new Map();
  const attrs = new Map();
  globalThis.window = {
    localStorage: { getItem: (key) => storage.get(key), setItem: (key, value) => storage.set(key, value) },
    __TAURI__: { event: {
      async emit(name, payload) { events.push([name, payload]); },
      async listen(name, callback) { listeners.set(name, callback); },
    } },
  };
  const { windowsTextRendering, initWindowsTextRendering, applyWindowsTextRendering, setWindowsTextRendering } =
    await import('../src/shell/windowsTextRendering.js');
  globalThis.document = { documentElement: {
    toggleAttribute(name, enabled) { attrs.set(name, enabled); },
  } };
  const enabled = () => attrs.get('data-windows-text-rendering');

  initWindowsTextRendering(true);
  applyWindowsTextRendering(true);
  assert.equal(enabled(), false);
  setWindowsTextRendering(true);
  applyWindowsTextRendering(true);
  assert.equal(enabled(), true);
  applyWindowsTextRendering(false); // 会话
  assert.equal(enabled(), false);
  applyWindowsTextRendering(true); // 离开会话
  assert.equal(enabled(), true);
  assert.deepEqual([...storage.values()], ['1']);

  initWindowsTextRendering(true, true);
  await Promise.resolve();
  assert.equal(enabled(), true);
  const [[event]] = events;
  listeners.get(event)({ payload: 'false' });
  assert.equal(enabled(), true);
  listeners.get(event)({ payload: false });
  assert.equal(enabled(), false);
  assert.equal(events.length, 1, 'viewers must not rebroadcast');

  initWindowsTextRendering(false);
  assert.equal(windowsTextRendering.value, false);
  applyWindowsTextRendering(true);
  setWindowsTextRendering(true);
  assert.equal(enabled(), false);
  assert.equal(events.length, 1);
});

test('the shipping entry points exclude the session page and official chat strip', () => {
  const read = (file) => readFileSync(new URL(`../src/${file}`, import.meta.url), 'utf8');
  assert.match(read('main.js'), /if \(!isChatStrip\) initWindowsTextRendering\(isWindows, !isMainShell\)/);
  assert.match(read('App.vue'), /applyWindowsTextRendering\(panel !== 'sessions'\)/);
  assert.match(read('shell/SettingsPanel.vue'), /v-if="isWindowsPlatform" class="windows-rendering-option"/);
});
