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

test('CI and release keep parallel quality gates, change-aware CI and trusted cache namespaces', () => {
  const sources = Object.fromEntries(
    ['desktop-ci.yml', 'desktop-release.yml'].map((name) => [
      name,
      readFileSync(new URL(`../.github/workflows/${name}`, import.meta.url), 'utf8'),
    ]),
  );
  const workflows = ['desktop-ci.yml', 'desktop-release.yml'].map((name) => {
    const source = sources[name];
    assert.doesNotMatch(source, /^\s+paths(?:-ignore)?:/m, 'Do not silently skip required checks');
    return jobs(source);
  });
  for (const [workflowIndex, workflow] of workflows.entries()) {
    const aggregate = workflow.get('quality');
    assert.match(aggregate, /name: Quality gates\n/);
    assert.match(aggregate, /if: \$\{\{ always\(\) \}\}/);
    assert.match(aggregate, /needs: \[quality-js, quality-rust\]/);
    assert.match(aggregate, /QUALITY_RESULTS: \$\{\{ toJSON\(needs\) \}\}/);
    assert.match(aggregate, /run: node scripts\/check-quality-results\.mjs/);

    const js = workflow.get('quality-js');
    const rust = workflow.get('quality-rust');
    assert.doesNotMatch(js, /needs:.*quality-rust/);
    assert.doesNotMatch(rust, /needs:.*quality-js/);
    assert.match(rust, /shared-key: ci-\$\{\{ runner.os \}\}-\$\{\{ runner.arch \}\}/);
    assert.match(js, /runs-on: macos-15-intel/);
    for (const block of [js, rust]) {
      assert.match(block, /save-if: \$\{\{ github.ref == 'refs\/heads\/main' \}\}/);
    }
    assert.match(js, /shared-key: protocol-fixture-/);

    if (workflowIndex === 0) {
      assert.match(js, /fetch-depth: 0/);
      // desktop-ci 按变更范围增量执行，不再每次全量；detect 输出驱动 job 内重步骤。
      assert.match(js, /--github-output/);
      assert.match(js, /--base /);
      assert.match(js, /--group js/);
      assert.doesNotMatch(js, /run: pnpm run check:js\n/);
      assert.match(rust, /--github-output/);
      assert.match(rust, /--base /);
      assert.match(rust, /--group rust --lint/);
      assert.doesNotMatch(rust, /run: npm run check:rust:fmt/);
      assert.doesNotMatch(rust, /run: npm run check:rust:tests/);
      assert.match(rust, /steps\.scope\.outputs\.rust == 'true'/);
      assert.match(rust, /platform: \[macos-15-intel, macos-15\]/);
      assert.match(rust, /runs-on: \$\{\{ matrix\.platform \}\}/);
    } else {
      // 发布流水线必须保留完整全量门禁。
      assert.match(js, /run: pnpm run check:js\n/);
      assert.match(rust, /run: npm run check:rust:fmt/);
      assert.match(rust, /run: npm run check:rust:tests/);
      assert.ok(rust.indexOf('run: npm run check:rust:fmt') < rust.indexOf('uses: Swatinem/rust-cache@'));
      assert.match(rust, /^    runs-on: macos-15$/m);
    }
  }
  const windows = workflows[0].get('windows-compile');
  assert.match(windows, /name: Windows compile \+ tests/);
  assert.match(windows, /steps\.scope\.outputs\.rust == 'true'/);
  assert.match(windows, /--github-output/);
  assert.match(windows, /--base /);
  assert.match(windows, /--group windows/);
  assert.doesNotMatch(windows, /uses: pnpm\/action-setup/);
  assert.doesNotMatch(windows, /run: pnpm /);
  assert.ok(sources['desktop-ci.yml'].includes('github.event.pull_request.base.sha || github.event.before'));
  const releaseBuild = workflows[1].get('build');
  assert.match(releaseBuild, /shared-key: release-\$\{\{ runner.os \}\}-\$\{\{ matrix.target \}\}/);
  assert.doesNotMatch(releaseBuild, /src-tauri\/target\/release\//);
  assert.match(workflows[1].get('publish'), /needs:.*quality/);
});

test('macOS release cache warmup covers both signed targets on arm64 and matches the signed build cache', () => {
  const readWorkflow = (name) => readFileSync(new URL(`../.github/workflows/${name}`, import.meta.url), 'utf8');
  const warmup = readWorkflow('desktop-release-cache.yml');
  const warmBuild = jobs(warmup).get('warm-macos');
  const signedBuild = jobs(readWorkflow('desktop-release.yml')).get('build');

  assert.match(warmup, /^on:\n  push:\n    branches: \[main\]/m);
  assert.doesNotMatch(warmup, /^  pull_request(?:_target)?:/m);
  assert.match(warmBuild, /if: github.ref == 'refs\/heads\/main'/);
  const signedTargets = [...signedBuild.matchAll(/- name: (macos-(?:intel|arm64))\n +platform: (\S+)\n +target: (\S+)/g)].map((match) => ({
    runner: match[2],
    target: match[3],
  }));
  assert.deepEqual(signedTargets, [
    { runner: 'macos-15', target: 'x86_64-apple-darwin' },
    { runner: 'macos-15', target: 'aarch64-apple-darwin' },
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
