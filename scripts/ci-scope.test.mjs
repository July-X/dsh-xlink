import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { FULL_SCOPE, resolveCIScope, selectCIBaseline } from './ci-scope.mjs';

function repo(t) {
  const root = mkdtempSync(join(tmpdir(), 'dsh-ci-scope-'));
  t.after(() => rmSync(root, { recursive: true, force: true, maxRetries: 3 }));
  const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
  git('init', '-b', 'main');
  git('config', 'user.name', 'CI test');
  git('config', 'user.email', 'ci@example.invalid');
  function commit(path, text) {
    const file = join(root, path);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, text);
    git('add', '--', path);
    git('commit', '-m', path);
    return git('rev-parse', 'HEAD');
  }
  commit(['src-tauri', 'src', 'lib.rs'].join('/'), 'mod probe;');
  const old = commit('.github/workflows/desktop-ci.yml', 'old workflow');
  const base = commit('.github/workflows/desktop-ci.yml', 'run: node scripts/ci-scope.mjs');
  return { root, git, commit, old, base };
}

const run = (head_sha, overrides = {}) => ({
  event: 'push', head_branch: 'main', status: 'completed', conclusion: 'success', head_sha, ...overrides,
});
const push = { ref: 'refs/heads/main' };

test('Cancelled Rust push cannot disappear when a later UI-only push supersedes it', (t) => {
  const { root, base, commit } = repo(t);
  const rust = commit(['src-tauri', 'src', 'probe.rs'].join('/'), 'fn probe() {}');
  const head = commit(['ui', 'src', 'probe.js'].join('/'), 'export const probe = true;');
  const selected = selectCIBaseline({
    root, eventName: 'push', event: push, head,
    runs: [run(rust, { conclusion: 'cancelled' }), run(head, { status: 'in_progress' }), run(base)],
  });
  assert.equal(selected, base);
  assert.deepEqual(resolveCIScope({ root, base: selected }),
    { base, js: true, rust: true, windows: true, native_ui: false });
  assert.equal(resolveCIScope({ root, base: rust }).rust, false,
    'Control: comparing only the previous push would lose the Rust change');
});

test('Nearest successful ancestor wins, unrelated or legacy results never advance coverage', (t) => {
  const { root, base, old, commit, git } = repo(t);
  const nearer = commit(['ui', 'src', 'one.js'].join('/'), 'export const one = 1;');
  git('checkout', '-b', 'side', base);
  const unrelated = commit('side.txt', 'side branch');
  git('checkout', 'main');
  const head = commit(['ui', 'src', 'two.js'].join('/'), 'export const two = 2;');
  const select = (runs) => selectCIBaseline({ root, eventName: 'push', event: push, head, runs });
  assert.equal(select([run(unrelated), run(base), run(nearer), run(old), run(head)]), nearer);
  assert.equal(select([run(old), run(unrelated), run(nearer, { conclusion: 'failure' })]), FULL_SCOPE);
  assert.equal(select([run(nearer, { event: 'pull_request' })]), FULL_SCOPE);
  assert.equal(select([]), FULL_SCOPE);
  assert.equal(select([run(nearer, { head_branch: 'side' })]), FULL_SCOPE);
});

test('PR uses its actual base; manual or absent history performs full checks', (t) => {
  const { root, base, commit } = repo(t);
  const head = commit(['ui', 'src', 'probe.js'].join('/'), 'export const x = 1;');
  const args = { root, eventName: 'pull_request', event: { pull_request: { base: { sha: base } } }, head };
  assert.equal(selectCIBaseline(args), base);
  assert.equal(selectCIBaseline({ ...args, event: { pull_request: { base: { sha: '0'.repeat(40) } } } }), FULL_SCOPE);
  assert.equal(selectCIBaseline({ ...args, eventName: 'workflow_dispatch' }), FULL_SCOPE);
  assert.deepEqual(resolveCIScope({ root, base }),
    { base, js: true, rust: false, windows: false, native_ui: false });
});

test('UI dependency changes require real native build without requesting full Rust checks', (t) => {
  const { root, base, commit } = repo(t);
  commit('package.json', '{"name":"test"}');
  assert.deepEqual(resolveCIScope({ root, base }),
    { base, js: true, rust: false, windows: false, native_ui: true });
});

test('Dispatcher changes conservatively recheck all tracked native and UI inputs', (t) => {
  const { root, base, commit } = repo(t);
  const rust = commit(['src-tauri', 'src', 'probe.rs'].join('/'), 'fn probe() {}');
  const pkg = commit('package.json', '{"name":"test"}');
  commit('.github/workflows/desktop-ci.yml', 'run: node scripts/ci-scope.mjs\n# updated');
  assert.ok(rust && base);
  const plan = resolveCIScope({ root, base: pkg });
  assert.deepEqual(plan, { base: FULL_SCOPE, js: true, rust: true, windows: true, native_ui: true });
});
