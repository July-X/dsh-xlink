// 判据本体：scripts/prepare-frontend-dist.mjs
//
// 「只补不覆盖」是这条纪律的核心：真前端的构建产物不能被占位页顶掉。
import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const script = fileURLToPath(new URL('./prepare-frontend-dist.mjs', import.meta.url));

function scratch(label) {
  return mkdtempSync(join(tmpdir(), `dsh-frontend-dist-${label}-`));
}

test('缺少前端产物目录时补一个最小占位页', () => {
  const base = scratch('create');
  const target = join(base, 'dist');
  try {
    execFileSync(process.execPath, [script, target], { encoding: 'utf8' });
    assert.match(readFileSync(join(target, 'index.html'), 'utf8'), /<!doctype html>/i);
  } finally {
    rmSync(base, { recursive: true, force: true });
  }
});

test('已有前端产物时原样保留，不被占位页顶掉', () => {
  const base = scratch('keep');
  const target = join(base, 'dist');
  try {
    execFileSync(process.execPath, [script, target], { encoding: 'utf8' });
    writeFileSync(join(target, 'index.html'), '<!doctype html><html>真前端</html>\n');
    execFileSync(process.execPath, [script, target], { encoding: 'utf8' });
    assert.match(readFileSync(join(target, 'index.html'), 'utf8'), /真前端/);
  } finally {
    rmSync(base, { recursive: true, force: true });
  }
});
