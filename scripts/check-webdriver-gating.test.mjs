import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const targetRoot = join(root, 'src-tauri', 'target');
const script = join(root, 'scripts', 'check-webdriver-gating.mjs');

function probe(target, marker) {
  const dir = join(targetRoot, target, 'release');
  mkdirSync(join(dir, '.fingerprint'), { recursive: true });
  writeFileSync(join(dir, 'dsh-xlink'), marker);
  return spawnSync(process.execPath, [script, '--profile', 'release', '--target', target], {
    cwd: root,
    encoding: 'utf8',
  });
}

test('artifact gate reads the selected Rust target directory', () => {
  mkdirSync(targetRoot, { recursive: true });
  const target = mkdtempSync(join(targetRoot, 'gating-test-'));
  try {
    const clean = probe(basename(target), 'clean release binary');
    assert.equal(clean.status, 0, clean.stderr);
    assert.match(clean.stdout, /release 产物层已核对/);
    const dirty = probe(basename(target), 'WDIO WebDriver plugin initialized on port');
    assert.equal(dirty.status, 1);
    assert.match(dirty.stderr, /WebDriver/);
  } finally {
    rmSync(target, { recursive: true, force: true });
  }
});
