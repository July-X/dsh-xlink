import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');
const { scripts } = JSON.parse(read('../package.json'));

function commands(name, definitions = scripts, parents = []) {
  assert.ok(!parents.includes(name), `循环检查入口：${[...parents, name].join(' → ')}`);
  assert.ok(definitions[name], `缺少检查入口：${name}`);
  return definitions[name].split(' && ').flatMap((command) => {
    const nested = command.match(/^npm run (\S+)$/);
    return nested ? commands(nested[1], definitions, [...parents, name]) : [command];
  });
}

function assertJavaScriptGates(definitions = scripts) {
  const actual = commands('check:js', definitions);
  for (const name of [
    'check:invariants', 'check:duplicates', 'check:webdriver-gating', 'check:builtin',
    'test:scripts', 'test:ui', 'test:smoke', 'test:plugin', 'build:ui', 'check:ui-bundle',
  ]) {
    for (const command of commands(name, definitions)) {
      assert.equal(actual.filter((item) => item === command).length, 1, `${name} 必须执行且只执行一次`);
    }
  }
  assert.ok(actual.indexOf(definitions['build:ui']) < actual.indexOf(definitions['check:ui-bundle']));
}

test('共用 JavaScript 清单覆盖每项保护，漏掉插件测试时会拒绝', () => {
  assertJavaScriptGates();
  assert.throws(() => assertJavaScriptGates({
    ...scripts, 'check:js': scripts['check:js'].replace('npm run test:plugin && ', ''),
  }), /test:plugin/);
});

test('检查入口不再包含源码行数预算', () => {
  assert.equal(scripts['check:code-budget'], undefined);
  assert.ok(commands('check').every((command) => !command.includes('check-code-budget')));
});

test('静态检查不编译 Rust；发布总闸保留单测、零警告和 release 条件编译检查', () => {
  assert.ok(commands('check:static').every((command) => !command.includes('cargo ')));
  const ci = commands('check:rust:ci');
  assert.ok(ci.some((command) => /^cargo fmt\b/.test(command) && command.endsWith('--check')));
  const rustTests = ci.filter((command) => /^cargo test\b/.test(command));
  assert.ok(rustTests.length > 0);
  for (const command of rustTests) {
    assert.match(command, /(?:^| )--locked(?: |$)/);
    assert.doesNotMatch(command, /(?:^| )--(?:release|profile)(?:[ =]|$)/, 'Rust 测试须使用默认测试 profile');
  }
  assert.ok(ci.some((command) => /^cargo clippy\b/.test(command) && command.includes('--locked') && command.endsWith('-- -D warnings')));
  const full = commands('check');
  for (const command of [...commands('check:js'), ...ci]) {
    assert.equal(full.filter((item) => item === command).length, 1, `发布总闸漏接或重复：${command}`);
  }
  assert.ok(full.some((command) => /^cargo check\b/.test(command) && command.includes('--release') && command.includes('--all-targets') && command.includes('--locked')));
  assert.equal(new Set(full).size, full.length, '总闸不应重复执行同一命令');
});

test('日常与发布的并行 quality job 共用清单，并先生成内置资源', () => {
  for (const name of ['desktop-ci', 'desktop-release']) {
    const source = read(`../.github/workflows/${name}.yml`);
    for (const [job, prepare, checks] of [
      ['quality-js', 'pnpm run prep:builtin', ['pnpm run check:js']],
      ['quality-rust', 'node scripts/prepare-builtin-plugins.mjs', ['npm run check:rust:fmt', 'npm run check:rust:tests']],
    ]) {
      const quality = source.match(new RegExp(`^  ${job}:\\n([\\s\\S]*?)(?=^  \\S|$(?![\\s\\S]))`, 'm'))?.[1];
      assert.ok(quality, `${name} 缺少 ${job}`);
      const runs = [...quality.matchAll(/^\s+run: (.+)$/gm)].map((match) => match[1]);
      for (const command of [prepare, ...checks]) {
        assert.equal(runs.filter((run) => run === command).length, 1, `${name}/${job}: ${command}`);
      }
      // fmt does not execute the application build script; all compilation follows prep.
      assert.ok(runs.indexOf(prepare) < runs.indexOf(checks.at(-1)));
      assert.ok(!runs.some((run) => /^cargo\b/.test(run)), 'Rust 清单应复用 package.json');
    }
  }
});
