import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const repo = resolve(process.argv[2]);
const root = mkdtempSync(join(tmpdir(), 'xlink-artifact-probe-'));
const version = '0.8.3';
const stem = `dsh-xlink_${version}_x64`;
const archive = `${stem}.app.tar.gz`;
const exe = `${stem}-setup.exe`;
const report = { checks: [], artifacts: {} };

function run(name, fixture, check) {
  const dir = join(root, String(report.checks.length));
  mkdirSync(dir);
  for (const [file, bytes] of Object.entries(fixture)) {
    mkdirSync(resolve(dir, file, '..'), { recursive: true });
    writeFileSync(join(dir, file), bytes);
  }
  const exec = (script, ...args) => {
    const result = spawnSync(process.execPath, [join(repo, 'scripts', script), ...args], { cwd: repo, encoding: 'utf8', timeout: 15000 });
    if (result.error) throw result.error;
    assert.notEqual(result.status, null);
    return result.status;
  };
  const normalize = () => exec('normalize-release-assets.mjs', '--bundle-dir', dir, '--version', version);
  const manifest = () => exec('generate-updater-manifest.mjs', '--artifacts-dir', dir, '--version', version,
    '--tag', `desktop-v${version}`, '--repository', 'example/xlink', '--manifest', join(dir, 'latest.json'), '--notes', join(dir, 'notes.md'));
  try {
    check({ dir, normalize, manifest });
    report.checks.push([name, 1]);
  } catch (error) {
    report.checks.push([name, 0, error.message]);
  }
}

const bundle = (base = stem, updater = 'dsh-xlink', sig = updater) => ({
  [`dmg/${base}.dmg`]: 'dmg', [`macos/${updater}.app.tar.gz`]: 'archive data', [`macos/${sig}.app.tar.gz.sig`]: 'darwin signature',
});
const release = (base = stem, macSig = base, winSig = base) => ({
  ...bundle(base, base, macSig), [`win/${base}-setup.exe`]: 'installer data', [`win/${winSig}-setup.exe.sig`]: 'windows signature',
});
const wrong = 'dsh-xlink_10.8.3_x64';
const normalized = ({ dir, normalize }) => {
  assert.equal(normalize(), 0);
  const files = readdirSync(join(dir, 'macos')).sort();
  assert.deepEqual(files, [archive, `${archive}.sig`]);
  const assets = Object.fromEntries(files.map(file => [file, readFileSync(join(dir, 'macos', file), 'utf8')]));
  assert.deepEqual(Object.values(assets), ['archive data', 'darwin signature']);
  report.artifacts.normalized = assets;
};
const rejectBundle = fixture => ({ dir, normalize }) => {
  assert.notEqual(normalize(), 0);
  assert.deepEqual(readdirSync(join(dir, 'macos')).sort(), Object.keys(fixture).filter(file => file.startsWith('macos/')).map(file => file.slice(6)).sort());
  for (const [file, bytes] of Object.entries(fixture)) assert.equal(readFileSync(join(dir, file), 'utf8'), bytes);
};
const rejectManifest = ({ dir, manifest }) => {
  assert.notEqual(manifest(), 0);
  assert.ok(!existsSync(join(dir, 'latest.json')) && !existsSync(join(dir, 'notes.md')));
};

try {
  run('generic macOS and byte preservation', bundle(), normalized);
  run('already normalized', bundle(stem, stem), normalized);
  const wrongBundle = bundle(wrong);
  run('wrong-version macOS collision', wrongBundle, rejectBundle(wrongBundle));
  const mismatchedBundle = bundle(stem, 'dsh-xlink', 'another-app');
  run('mismatched bundle signature', mismatchedBundle, rejectBundle(mismatchedBundle));
  run('updater manifest and aliases', release(), ({ dir, manifest }) => {
    assert.equal(manifest(), 0);
    const value = JSON.parse(readFileSync(join(dir, 'latest.json'), 'utf8'));
    const url = `https://github.com/example/xlink/releases/download/desktop-v${version}/`;
    const mac = { signature: 'darwin signature', url: url + archive };
    const win = { signature: 'windows signature', url: url + exe };
    assert.equal(value.version, version);
    assert.deepEqual(value.platforms, { 'darwin-x86_64': mac, 'darwin-x86_64-app': mac, 'windows-x86_64': win, 'windows-x86_64-nsis': win });
    report.artifacts.latest = { version: value.version, platforms: value.platforms };
  });
  run('wrong-version manifest collision', release(wrong), rejectManifest);
  run('mismatched macOS manifest signature', release(stem, `other_${version}_x64`), rejectManifest);
  run('mismatched Windows manifest signature', release(stem, stem, `other_${version}_x64`), rejectManifest);
  console.log(JSON.stringify(report, null, 2));
} finally {
  rmSync(root, { recursive: true, force: true });
}
