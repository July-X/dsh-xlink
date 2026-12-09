import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import test from 'node:test';

const directory = new URL('../src-tauri/capabilities/', import.meta.url);

test('session privileges follow stable WebView labels, not their host window', () => {
  const sessionLabels = new Map([
    ['default.json', 'main'],
    ['harness-remote.json', 'harness'],
    ['mcode-remote.json', 'mcode-workbench'],
    ['official-chat-remote.json', 'official-chat-tab-*'],
    ['official-chat-strip.json', 'official-chat-strip'],
  ]);
  const standalone = new Set(['log-viewer', 'usage-viewer', 'subscription-viewer']);
  for (const [file, label] of sessionLabels) {
    const capability = JSON.parse(readFileSync(new URL(file, directory), 'utf8'));
    assert.deepEqual(capability.webviews, [label], file);
  }
  for (const file of readdirSync(directory).filter((name) => name.endsWith('.json'))) {
    const capability = JSON.parse(readFileSync(new URL(file, directory), 'utf8'));
    assert.ok((capability.windows ?? []).every((label) => standalone.has(label)), file);
    assert.equal(capability.permissions.includes('allow-local-commands'), file === 'default.json', file);
    if (file === 'default.json') assert.equal(capability.remote, undefined, file);
  }
});
