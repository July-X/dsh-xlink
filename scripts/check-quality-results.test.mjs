import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { checkQualityResults } from './check-quality-results.mjs';

const successful = {
  'quality-js': { result: 'success' },
  'quality-rust': { result: 'success' },
};

test('quality aggregate requires both jobs and rejects missing, skipped, cancelled and failed results', () => {
  assert.deepEqual(checkQualityResults(successful), []);
  for (const name of Object.keys(successful)) {
    for (const result of ['failure', 'skipped', 'cancelled', undefined]) {
      assert.deepEqual(checkQualityResults({ ...successful, [name]: { result } }), [name]);
    }
    const missing = { ...successful };
    delete missing[name];
    assert.deepEqual(checkQualityResults(missing), [name]);
  }
  assert.equal(checkQualityResults(null).length, 2);
});

test('quality aggregate CLI fails closed on absent and malformed input', () => {
  for (const input of ['', '{', 'null', '{}', JSON.stringify(successful)]) {
    const result = spawnSync(process.execPath, ['scripts/check-quality-results.mjs'], {
      cwd: new URL('../', import.meta.url),
      env: { ...process.env, QUALITY_RESULTS: input },
      encoding: 'utf8',
    });
    assert.equal(result.status, input === JSON.stringify(successful) ? 0 : 1, result.stderr);
  }
});

function jobs(source) {
  const blocks = new Map();
  for (const match of source.matchAll(/^  ([\w-]+):\n([\s\S]*?)(?=^  [\w-]+:\n|$(?![\s\S]))/gm)) {
    blocks.set(match[1], match[2].split('\n').filter((line) => !line.trimStart().startsWith('#')).join('\n'));
  }
  return blocks;
}

function ciResults(outputs, results = {}) {
  return {
    scope: { result: 'success', outputs: { base: 'a'.repeat(40), ...outputs } },
    ...results,
  };
}

test('CI gate accepts only explicitly planned skips and never a cancelled or absent job', () => {
  const flags = { js: 'true', rust: 'false', windows: 'false', native_ui: 'false' };
  const outcomes = {
    'quality-js': { result: 'success' },
    'quality-rust': { result: 'skipped' },
    'windows-compile': { result: 'skipped' },
  };
  const passed = ciResults(flags, outcomes);
  assert.deepEqual(checkQualityResults(passed, 'ci'), []);
  for (const job of Object.keys(outcomes)) {
    for (const result of ['failure', 'cancelled', undefined]) {
      assert.deepEqual(checkQualityResults({ ...passed, [job]: { result } }, 'ci'), [job]);
    }
    const missing = { ...passed };
    delete missing[job];
    assert.deepEqual(checkQualityResults(missing, 'ci'), [job]);
  }
  assert.deepEqual(checkQualityResults({ ...passed, scope: { result: 'failure' } }, 'ci'), ['scope']);
  assert.deepEqual(checkQualityResults(ciResults({ ...flags, rust: '' }, outcomes), 'ci'), ['scope']);
  assert.deepEqual(checkQualityResults(ciResults({ ...flags, base: '' }, outcomes), 'ci'), ['scope']);
  assert.deepEqual(checkQualityResults(ciResults({ ...flags, native_ui: 'true' }, outcomes), 'ci'),
    ['quality-rust', 'windows-compile']);
  assert.deepEqual(checkQualityResults(ciResults({ ...flags, rust: 'true', windows: 'true' }, outcomes), 'ci'),
    ['quality-rust', 'windows-compile']);
  const nativePassed = { ...outcomes, 'quality-rust': { result: 'success' }, 'windows-compile': { result: 'success' } };
  assert.deepEqual(checkQualityResults(ciResults({ ...flags, native_ui: 'true' }, nativePassed), 'ci'), []);
  assert.deepEqual(checkQualityResults(passed, 'unknown'), ['invalid-quality-mode']);
});

test('CI dispatches before runner allocation; release keeps full native quality and signature gates', () => {
  const readWorkflow = (name) => readFileSync(new URL(`../.github/workflows/${name}`, import.meta.url), 'utf8');
  const ciSource = readWorkflow('desktop-ci.yml');
  const releaseSource = readWorkflow('desktop-release.yml');
  for (const source of [ciSource, releaseSource]) {
    assert.doesNotMatch(source, /^\s+paths(?:-ignore)?:/m, 'Do not silently skip required checks');
  }
  const ci = jobs(ciSource);
  const release = jobs(releaseSource);
  for (const workflow of [ci, release]) {
    const aggregate = workflow.get('quality');
    assert.match(aggregate, /name: Quality gates\n/);
    assert.match(aggregate, /if: \$\{\{ always\(\) \}\}/);
    assert.match(aggregate, /runs-on: ubuntu-latest/);
    assert.match(aggregate, /QUALITY_RESULTS: \$\{\{ toJSON\(needs\) \}\}/);
    assert.match(aggregate, /run: node scripts\/check-quality-results\.mjs/);
    const js = workflow.get('quality-js');
    const rust = workflow.get('quality-rust');
    assert.match(js, /runs-on: ubuntu-latest/);
    assert.doesNotMatch(js, /needs:.*quality-rust/);
    assert.doesNotMatch(rust, /needs:.*quality-js/);
    assert.match(rust, /shared-key: ci-\$\{\{ runner.os \}\}-\$\{\{ runner.arch \}\}/);
    for (const block of [js, rust]) {
      assert.match(block, /save-if: \$\{\{ github.ref == 'refs\/heads\/main' \}\}/);
    }
    assert.match(js, /shared-key: protocol-fixture-/);
  }
  const scope = ci.get('scope');
  assert.match(scope, /runs-on: ubuntu-latest/);
  assert.match(scope, /actions: read/);
  assert.match(scope, /fetch-depth: 0/);
  assert.match(scope, /run: node scripts\/ci-scope\.mjs/);
  const ciGate = ci.get('quality');
  assert.match(ciGate, /needs: \[scope, quality-js, quality-rust, windows-compile\]/);
  assert.match(ciGate, /QUALITY_MODE: ci/);
  const ciJs = ci.get('quality-js');
  assert.match(ciJs, /^    if: needs.scope.outputs.js == 'true'$/m);
  assert.match(ciJs, /--group js/);
  const ciRust = ci.get('quality-rust');
  const windows = ci.get('windows-compile');
  assert.match(ciRust, /^    if: needs.scope.outputs.rust == 'true' \|\| needs.scope.outputs.native_ui == 'true'$/m);
  assert.match(windows, /^    if: needs.scope.outputs.windows == 'true' \|\| needs.scope.outputs.native_ui == 'true'$/m);
  assert.match(ciRust, /platform: \[macos-15-intel, macos-15\]/);
  assert.match(ciRust, /runs-on: \$\{\{ matrix\.platform \}\}/);
  assert.match(ciRust, /--group rust --lint --full-rust-tests/);
  assert.match(windows, /--group windows --full-rust-tests/);
  for (const block of [ciJs, ciRust, windows]) {
    assert.match(block, /needs: scope/);
    assert.match(block, /BASE_SHA: \$\{\{ needs.scope.outputs.base \}\}/);
    assert.doesNotMatch(block, /--github-output/);
  }
  for (const block of [ciRust, windows]) {
    assert.match(block, /- name: Install native UI build dependencies\n        if: needs.scope.outputs.native_ui == 'true'/);
    assert.match(block, /- name: Verify native UI build\n        if: needs.scope.outputs.native_ui == 'true'\n        run: pnpm run build:ui && pnpm run check:ui-bundle/);
  }
  const releaseJs = release.get('quality-js');
  const releaseRust = release.get('quality-rust');
  assert.match(release.get('quality'), /needs: \[quality-js, quality-rust\]/);
  assert.doesNotMatch(release.get('quality'), /QUALITY_MODE: ci/);
  assert.match(releaseJs, /run: pnpm run check:js\n/);
  assert.match(releaseRust, /run: npm run check:rust:fmt/);
  assert.match(releaseRust, /run: npm run check:rust:tests/);
  assert.ok(releaseRust.indexOf('run: npm run check:rust:fmt') < releaseRust.indexOf('uses: Swatinem/rust-cache@'));
  assert.match(releaseRust, /^    runs-on: macos-15-intel$/m);
  assert.match(release.get('preflight'), /runs-on: ubuntu-latest/);
  const releaseBuild = release.get('build');
  assert.match(releaseBuild, /shared-key: release-\$\{\{ runner.os \}\}-\$\{\{ matrix.target \}\}/);
  assert.doesNotMatch(releaseBuild, /src-tauri\/target\/release\//);
  assert.match(release.get('publish'), /needs: \[preflight, quality, build\]/);
  assert.match(release.get('publish'), /runs-on: ubuntu-latest/);
  assert.match(release.get('publish'), /needs.preflight.result == 'success' && needs.quality.result == 'success' && needs.build.result == 'success'/);
});

test('macOS release cache warmup covers the signed Intel target and matches the signed build cache', () => {
  const readWorkflow = (name) => readFileSync(new URL(`../.github/workflows/${name}`, import.meta.url), 'utf8');
  const warmup = readWorkflow('desktop-release-cache.yml');
  const warmBuild = jobs(warmup).get('warm-macos');
  const signedBuild = jobs(readWorkflow('desktop-release.yml')).get('build');

  assert.match(warmup, /^on:\n  push:\n    branches: \[main\]/m);
  assert.doesNotMatch(warmup, /^  pull_request(?:_target)?:/m);
  assert.doesNotMatch(warmup, /^\s+- '(?:package\.json|pnpm-lock\.yaml)'/m);
  assert.match(warmBuild, /if: github.ref == 'refs\/heads\/main'/);
  const signedTargets = [...signedBuild.matchAll(/- name: (macos-(?:intel|arm64))\n +platform: (\S+)\n +target: (\S+)/g)].map((match) => ({
    runner: match[2],
    target: match[3],
  }));
  assert.deepEqual(signedTargets, [
    { runner: 'macos-15-intel', target: 'x86_64-apple-darwin' },
  ]);
  const warmTargets = [...warmBuild.matchAll(/- name: [^\n]+\n +platform: (\S+)\n +target: (\S+)/g)].map((match) => ({
    runner: match[1],
    target: match[2],
  }));
  assert.deepEqual(warmTargets, signedTargets);
  assert.match(warmBuild, /runs-on: \$\{\{ matrix\.platform \}\}/);
  assert.doesNotMatch(warmup, /secrets\.|uses: actions\/upload-artifact|contents: write/);

  const cacheStep = (job) => job.match(/      - name: Cache Rust release dependencies\n([\s\S]*?)(?=\n      - |$)/)?.[1];
  const signedCache = cacheStep(signedBuild);
  assert.ok(signedCache);
  assert.match(signedCache, /cache-workspace-crates: false/);
  assert.equal(cacheStep(warmBuild)?.replace(/^        id: rust-cache\n/m, ''), signedCache);
  for (const build of [signedBuild, warmBuild]) {
    assert.ok(build.includes('rustup target add "${{ matrix.target }}"'));
  }
  const signedCommand = signedBuild.match(/\bif (pnpm exec tauri build .+); then/)?.[1];
  assert.ok(signedCommand?.endsWith(' -- --locked'));
  assert.ok(signedCommand?.includes('--target "${{ matrix.target }}"'));
  const warmCommand = warmBuild.match(/if: steps\.rust-cache\.outputs\.cache-hit != 'true'\n        run: (pnpm exec tauri build .+)/)?.[1];
  assert.equal(warmCommand, signedCommand.replace('tauri build ', 'tauri build --no-bundle '));
});
