import assert from 'node:assert/strict';
import test from 'node:test';
import { bypassesTauriBridge } from './lib/ui-tauri-boundary.mjs';

test('only the bridge can use the raw Tauri globals and imports', () => {
  assert.equal(bypassesTauriBridge('ui/src/shell/bridge.js', 'window.__TAURI__.core'), false);
  assert.equal(bypassesTauriBridge('ui/src/other.js', '// window.__TAURI__.core'), false);
  assert.equal(bypassesTauriBridge('ui/src/other.js', `import { invoke } from './shell/bridge.js'; invoke('status');`), false);
  assert.equal(bypassesTauriBridge('ui/src/bridge.js', 'window.__TAURI__.core'), true);
  assert.equal(bypassesTauriBridge('ui/src/other.js', `globalThis['__TAURI_INTERNALS__'].invoke('status');`), true);
  assert.equal(bypassesTauriBridge('ui/src/other.vue', `<script setup>await import('@tauri-apps/api/core');</script>`), true);
  assert.equal(bypassesTauriBridge('ui/src/other.vue', `<script>const { __TAURI__ } = window;</script>`), true);
});
