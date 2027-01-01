import assert from 'node:assert/strict';
import test from 'node:test';
import { spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const script = join(dirname(fileURLToPath(import.meta.url)), 'prepare-pstack-i18n.mjs');

function makeRepo({ missing = false } = {}) {
  const root = mkdtempSync(join(tmpdir(), 'pstack-i18n-test-'));
  mkdirSync(join(root, 'scripts'), { recursive: true });
  cpSync(script, join(root, 'scripts', 'prepare-pstack-i18n.mjs'));
  const resources = join(root, 'src-tauri', 'resources');
  const bundle = join(resources, 'pstack');
  const locale = join(resources, 'pstack-i18n', 'zh-CN');
  mkdirSync(join(bundle, 'skills', 'alpha'), { recursive: true });
  mkdirSync(join(locale, 'skills', 'alpha'), { recursive: true });
  writeFileSync(join(bundle, 'pstack-version.json'), JSON.stringify({ upstreamVersion: 'v1', upstreamCommit: 'a'.repeat(40) }));
  writeFileSync(join(bundle, 'bundle-manifest.json'), JSON.stringify({ mirrorTag: 'mirror/v1', mirrorCommit: 'b'.repeat(40) }));
  writeFileSync(join(bundle, 'skills', 'alpha', 'SKILL.md'), '# upstream\n');
  writeFileSync(join(locale, 'skills', 'alpha', 'SKILL.md'), '# 中文\n');
  if (missing) {
    mkdirSync(join(locale, 'skills', 'ghost'), { recursive: true });
    writeFileSync(join(locale, 'skills', 'ghost', 'SKILL.md'), '# 幽灵\n');
  }
  return { root, resources, bundle, locale, manifest: join(locale, 'manifest.json') };
}

function run(root, args = []) {
  return spawnSync(process.execPath, [join(root, 'scripts', 'prepare-pstack-i18n.mjs'), ...args], { encoding: 'utf8' });
}

test('译文在上游快照缺原文时失败退出，不写半份清单', () => {
  const repo = makeRepo({ missing: true });
  try {
    const result = run(repo.root);
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, /skills\/ghost\/SKILL\.md/);
    assert.equal(existsSync(repo.manifest), false, '缺失项不得静默生成清单');
  } finally {
    rmSync(repo.root, { recursive: true, force: true });
  }
});

test('--check 只比对不改写，清单过期或无清单都失败', () => {
  const repo = makeRepo();
  try {
    assert.equal(run(repo.root, ['--check']).status, 1, '缺少 manifest 要失败');
    const written = run(repo.root);
    assert.equal(written.status, 0, written.stderr);
    const before = readFileSync(repo.manifest, 'utf8');
    assert.deepEqual(Object.keys(JSON.parse(before).files), ['skills/alpha/SKILL.md']);
    assert.equal(run(repo.root, ['--check']).status, 0, '一致时应通过');
    writeFileSync(join(repo.bundle, 'skills', 'alpha', 'SKILL.md'), '# upstream changed\n');
    const stale = run(repo.root, ['--check']);
    assert.equal(stale.status, 1, '上游变化后旧清单必须失败');
    assert.equal(readFileSync(repo.manifest, 'utf8'), before, '--check 不得改写清单');
    assert.equal(run(repo.root).status, 0);
    assert.equal(run(repo.root, ['--check']).status, 0);
  } finally {
    rmSync(repo.root, { recursive: true, force: true });
  }
});
