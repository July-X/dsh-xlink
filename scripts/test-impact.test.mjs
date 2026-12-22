import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import {
  listTestFiles,
  planImpact,
  resolveChangedFiles,
  runCommand,
} from './test-impact.mjs';

// 用分段拼接仓库样例路径，避免本测试自身因为包含完整样例路径字符串而被
// 依赖扫描误判为「改了那个文件就要跑本测试」。
const repoPath = (...parts) => parts.join('/');

const DOCS_README = repoPath('docs', 'README.md');
const DOCS_UNKNOWN = repoPath('docs', 'some-unknown.md');
const UI_SCHEMA = repoPath('ui', 'src', 'shell', 'ipc-schema.js');
const PLUGIN_POLICY = repoPath('plugins', 'memory', 'host', 'policy.js');
const WEBSITE_SITE = repoPath('website', 'site.js');
const PREPARE_FRONTEND = repoPath('scripts', 'prepare-frontend-dist.mjs');
const PREPARE_FRONTEND_TEST = repoPath('scripts', 'prepare-frontend-dist.test.mjs');
const FIXTURE_RUNNER = repoPath('scripts', 'lib', 'rust-fixture-runner.mjs');
const P2_PROTOCOL_TEST = repoPath('scripts', 'p2-protocol.test.mjs');
const RUST_QUERY = repoPath('src-tauri', 'src', 'memory', 'query.rs');
const CARGO_TOML = repoPath('src-tauri', 'Cargo.toml');
const RUST_LIB = repoPath('src-tauri', 'src', 'lib.rs');
const RUST_FILES_COMMON = repoPath('src-tauri', 'src', 'lan_transfer', 'files_common.rs');
const RUST_FILES_TESTS = repoPath('src-tauri', 'src', 'lan_transfer', 'files_tests.rs');
const RUST_FIXTURE = repoPath('src-tauri', 'src', 'hooks', 'fixtures', 'create_mixed.json');
const RUST_TITLEBAR = repoPath('src-tauri', 'src', 'harness', 'titlebar-pulse.js');
const SMOKE_TEST = repoPath('scripts', 'smoke-pullstring.mjs');
const UI_BUDGET_SCRIPT = repoPath('scripts', 'check-ui-bundle-budget.mjs');
const LOCKFILE = 'pnpm-lock.yaml';

const commandText = (command) => [command.command, ...command.args].join(' ');
const findCommand = (plan, id) => plan.commands.find((command) => command.id === id);
const commandIds = (plan) => plan.commands.map((command) => command.id);
const missingArtifacts = () => false;

test('docs-only 只运行 invariants，不带动完整 UI / plugin / Rust 门禁', () => {
  const plan = planImpact({ changedFiles: [DOCS_README] });
  assert.deepEqual(plan.commands.map((command) => command.id), ['check-invariants']);
  assert.ok(plan.commands[0].reason.includes(DOCS_README));
  assert.deepEqual(plan.groups, { js: true, rust: false, windows: false });
  const text = plan.commands.map(commandText).join('\n');
  assert.doesNotMatch(text, /test:ui|test:plugin|check:js|check:rust:tests|cargo test/);
});

test('代表性 UI 源码命中相关测试子集，并先构建 UI 再校验预算', () => {
  const plan = planImpact({ changedFiles: [UI_SCHEMA] });
  const totalUi = listTestFiles().ui.length;
  const tests = findCommand(plan, 'js-ui-tests');
  assert.ok(tests, '必须选中 UI 测试');
  assert.deepEqual(tests.args.slice(0, 2), ['--test', '--test-concurrency=6']);
  const testFiles = tests.args.filter((arg) => arg.startsWith('ui/test/') && arg.endsWith('.test.js'));
  assert.ok(testFiles.includes(repoPath('ui', 'test', 'ipcContract.test.js')));
  assert.ok(testFiles.includes(repoPath('ui', 'test', 'ipcCall.test.js')));
  assert.ok(testFiles.includes(repoPath('ui', 'test', 'ipcTransport.test.js')));
  assert.ok(testFiles.length > 0 && testFiles.length < totalUi, `UI 测试应为子集：${testFiles.length}/${totalUi}`);

  const ids = commandIds(plan);
  assert.ok(ids.includes('build-ui'));
  assert.ok(ids.includes('check-ui-bundle'));
  assert.ok(ids.indexOf('build-ui') < ids.indexOf('check-ui-bundle'));
  assert.match(commandText(findCommand(plan, 'build-ui')), /vite\.js build$/);
  assert.ok(plan.groups.rust === false);
});

test('代表性插件源码只命中该插件测试，内置插件附带 prep/check builtin', () => {
  const plan = planImpact({ changedFiles: [PLUGIN_POLICY] });
  const totalPlugins = listTestFiles().plugins.length;
  const tests = findCommand(plan, 'js-plugin-tests');
  assert.ok(tests, '必须选中插件测试');
  const testFiles = tests.args.slice(1).filter((arg) => arg.startsWith('plugins/'));
  assert.ok(testFiles.includes(repoPath('plugins', 'memory', 'test', 'smoke.test.mjs')));
  assert.ok(testFiles.includes(repoPath('plugins', 'memory', 'test', 'assembly.test.mjs')));
  assert.ok(testFiles.length > 0 && testFiles.length < totalPlugins, `${testFiles.length}/${totalPlugins}`);
  assert.ok(
    testFiles.every((file) => file.startsWith(repoPath('plugins', 'memory', 'test'))),
    `只应命中 memory 插件测试：${testFiles.join(', ')}`,
  );

  const ids = commandIds(plan);
  assert.ok(ids.includes('prep-builtin'));
  assert.ok(ids.includes('check-builtin'));
  assert.ok(ids.indexOf('prep-builtin') < ids.indexOf('check-builtin'));
  assert.ok(plan.groups.rust === false);
});

test('代表性 scripts 脚本命中对应测试；协议夹具消费者计划先构建夹具再跑测试', () => {
  const scriptsPlan = planImpact({ changedFiles: [PREPARE_FRONTEND] });
  const tests = findCommand(scriptsPlan, 'js-script-tests');
  assert.ok(tests);
  assert.equal(tests.args[0], '--test');
  const testFiles = tests.args.slice(1);
  assert.ok(testFiles.includes(PREPARE_FRONTEND_TEST));
  assert.ok(testFiles.length > 0 && testFiles.length < listTestFiles().scripts.length);

  const fixturePlan = planImpact({ changedFiles: [FIXTURE_RUNNER] });
  const fixture = findCommand(fixturePlan, 'build-protocol-fixture');
  assert.ok(fixture, '协议夹具消费者需要 fixture build 前置');
  assert.equal(fixture.command, 'cargo');
  assert.ok(fixture.args.includes('--manifest-path'));
  assert.ok(fixture.args.includes(repoPath('src-tauri', 'protocol-fixture', 'Cargo.toml')));
  assert.ok(fixture.args.includes('--locked'));
  assert.ok(fixture.args.includes('p1_protocol_fixture'));
  const scriptTests = findCommand(fixturePlan, 'js-script-tests');
  assert.ok(scriptTests);
  assert.ok(scriptTests.args.includes(P2_PROTOCOL_TEST));
  const ids = commandIds(fixturePlan);
  assert.ok(ids.indexOf('build-protocol-fixture') < ids.indexOf('js-script-tests'));
});

test('website 变更只跑 website 测试', () => {
  const plan = planImpact({ changedFiles: [WEBSITE_SITE] });
  assert.deepEqual(commandIds(plan), ['check-invariants', 'js-website-tests']);
  const tests = findCommand(plan, 'js-website-tests');
  assert.deepEqual(tests.args, ['--test', repoPath('website', 'site.test.mjs')]);
  assert.equal(plan.groups.rust, false);
});

test('Rust 源码变更只跑相关模块的测试，prep 排在 cargo 前且默认不带 Clippy', () => {
  // files_common 被别的模块调用，files_tests 经 #[path] 挂在 files::tests 下；
  // 所以按目录链前缀圈定（超集，不会漏跑自己的测试），跨模块回归由 CI 全量兜底。
  for (const [file, scope] of [
    [RUST_QUERY, 'memory'],
    [RUST_FILES_COMMON, 'lan_transfer'],
    [RUST_FILES_TESTS, 'lan_transfer'],
    // fixtures 只是数据目录，不是模块：前缀要退到真正的模块目录 hooks，
    // 否则过滤词匹配不到任何测试，等于静默跳过。
    [RUST_FIXTURE, 'hooks'],
  ]) {
    const plan = planImpact({
      changedFiles: [file],
      group: 'rust',
      exists: missingArtifacts,
    });
    assert.equal(plan.groups.rust, true);
    const ids = commandIds(plan);
    for (const prep of ['prep-frontend-dist', 'prep-builtin-rust', 'prep-pstack-rust']) {
      assert.ok(ids.includes(prep), `缺少 prep：${prep}`);
    }
    const firstCargo = plan.commands.findIndex((command) => command.command === 'cargo');
    assert.ok(firstCargo > 0);
    for (const prep of ['prep-frontend-dist', 'prep-builtin-rust', 'prep-pstack-rust']) {
      assert.ok(ids.indexOf(prep) < firstCargo, `${prep} 必须排在 cargo 编译前`);
      assert.equal(plan.commands[ids.indexOf(prep)].command, process.execPath);
    }

    const check = findCommand(plan, 'rust-check');
    assert.ok(check);
    assert.equal(check.command, 'cargo');
    assert.ok(check.args.includes('--locked'));
    const tests = plan.commands.filter(
      (command) => command.command === 'cargo' && command.args[0] === 'test',
    );
    assert.equal(tests.length, 1);
    assert.equal(tests[0].id, 'rust-test-scoped');
    assert.deepEqual(tests[0].args.slice(-3), ['--lib', '--', scope]);
    assert.ok(tests[0].args.includes('--lib'));
    assert.ok(!plan.commands.some((command) => command.args.includes('clippy')));
    assert.ok(findCommand(plan, 'rust-fmt'));
  }
});

test('Rust #[path] 跨目录时回退完整单测，同目录仍按模块过滤', (t) => {
  for (const [attribute, local] of [
    ['#[path = "alpha/shared.rs"]', false],
    ['# [ path =\n r#"alpha/shared.rs"# ]', false],
    ['#[path = "shared.rs"]', true],
  ]) {
    const root = mkdtempSync(join(tmpdir(), 'dsh-xlink-impact-path-'));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    const src = join(root, 'src-tauri', 'src');
    mkdirSync(join(src, 'alpha'), { recursive: true });
    const declaration = `${attribute} mod external;`;
    writeFileSync(join(src, 'lib.rs'), `mod alpha;\n${local ? '' : declaration}`);
    writeFileSync(join(src, 'alpha', 'mod.rs'), local ? declaration : '');
    const file = repoPath('src-tauri', 'src', 'alpha', 'shared.rs');
    writeFileSync(join(root, file), '#[test] fn probe() {}');
    const plan = planImpact({ root, changedFiles: [file], group: 'rust' });
    const command = plan.commands.find((item) => item.args[0] === 'test');
    assert.equal(command.id, local ? 'rust-test-scoped' : 'rust-test-full', attribute);
    const expected = local ? ['--lib', '--', 'alpha'] : ['--lib'];
    assert.deepEqual(command.args.slice(-expected.length), expected);
  }
});

test('--full-rust-tests 让 Rust 源码变更回退完整 --lib 单测', () => {
  const plan = planImpact({
    changedFiles: [RUST_QUERY],
    group: 'rust',
    fullRustTests: true,
    exists: missingArtifacts,
  });
  const tests = plan.commands.filter(
    (command) => command.command === 'cargo' && command.args[0] === 'test',
  );
  assert.equal(tests.length, 1);
  assert.equal(tests[0].id, 'rust-test-full');
  assert.deepEqual(tests[0].args.slice(-2), ['--locked', '--lib']);
});

test('Rust 全局输入（Cargo.toml / lib.rs）回退完整门禁，--lint 才加 Clippy', () => {
  for (const file of [CARGO_TOML, RUST_LIB]) {
    const plan = planImpact({
      changedFiles: [file],
      group: 'rust',
      lint: true,
      exists: missingArtifacts,
    });
    const ids = commandIds(plan);
    for (const prep of ['prep-frontend-dist', 'prep-builtin-rust', 'prep-pstack-rust']) {
      assert.ok(ids.includes(prep), `${file} 必须有 prep：${prep}`);
    }
    assert.ok(findCommand(plan, 'rust-fmt'));
    // 带 Clippy 时不再单独跑 cargo check：clippy --all-targets 查的是同一份代码。
    assert.equal(findCommand(plan, 'rust-check'), undefined);
    const fullTest = findCommand(plan, 'rust-test-full');
    assert.ok(fullTest, `${file} 必须回退完整 cargo test --lib`);
    assert.deepEqual(fullTest.args.slice(-2), ['--locked', '--lib']);
    assert.equal(
      plan.commands.filter((command) => command.command === 'cargo' && command.args[0] === 'test').length,
      1,
    );
    const clippy = findCommand(plan, 'rust-clippy');
    assert.ok(clippy, '--lint 必须加 Clippy');
    assert.equal(clippy.command, 'cargo');
    assert.ok(clippy.args.includes('--locked'));
    assert.ok(clippy.args.includes('--all-targets'));
    assert.deepEqual(clippy.args.slice(-3), ['--', '-D', 'warnings']);
    const firstCargo = plan.commands.findIndex((command) => command.command === 'cargo');
    assert.ok(ids.indexOf('prep-pstack-rust') < firstCargo);
  }

  const noLint = planImpact({
    changedFiles: [CARGO_TOML],
    group: 'rust',
    exists: missingArtifacts,
  });
  assert.ok(!noLint.commands.some((command) => command.args.includes('clippy')));
  assert.ok(findCommand(noLint, 'rust-check'), '不带 Clippy 时仍要跑 cargo check');
});

test('windows 组只做 prep + cargo test，不含 fmt / clippy / cargo check', () => {
  for (const file of [RUST_QUERY, RUST_FILES_TESTS, CARGO_TOML]) {
    const plan = planImpact({
      changedFiles: [file],
      group: 'windows',
      lint: true,
      exists: missingArtifacts,
    });
    const text = plan.commands.map(commandText).join('\n');
    assert.doesNotMatch(text, /\bfmt\b|\bclippy\b|\bcheck --manifest-path\b/);
    const ids = commandIds(plan);
    const firstCargo = plan.commands.findIndex((command) => command.command === 'cargo');
    for (const prep of ['prep-frontend-dist', 'prep-builtin-rust', 'prep-pstack-rust']) {
      assert.ok(ids.includes(prep), `windows 缺少 prep：${prep}`);
      assert.ok(ids.indexOf(prep) < firstCargo);
      assert.equal(plan.commands[ids.indexOf(prep)].command, process.execPath);
    }
    const tests = plan.commands.filter(
      (command) => command.command === 'cargo' && command.args[0] === 'test',
    );
    assert.equal(tests.length, 1);
    if (file === CARGO_TOML) {
      assert.equal(tests[0].id, 'rust-test-full');
      assert.deepEqual(tests[0].args.slice(-2), ['--locked', '--lib']);
    } else {
      assert.equal(tests[0].id, 'rust-test-scoped');
      assert.ok(tests[0].args.includes('--'));
    }
  }
});

test('package.json 回退全部 scripts / UI / smoke 测试并构建 UI，plugin / Rust 只按需', () => {
  const files = listTestFiles();
  const plan = planImpact({ changedFiles: ['package.json'] });
  assert.deepEqual(plan.groups, { js: true, rust: false, windows: false });
  const scriptTests = findCommand(plan, 'js-script-tests');
  assert.ok(scriptTests);
  assert.deepEqual(scriptTests.args.slice(0, 1), ['--test']);
  assert.deepEqual(scriptTests.args.slice(1), files.scripts);
  const smoke = findCommand(plan, 'js-smoke-test');
  assert.ok(smoke);
  assert.deepEqual(smoke.args, [SMOKE_TEST]);
  const idList = commandIds(plan);
  assert.ok(!idList.some((id) => id.startsWith('rust-')));
  assert.ok(
    !plan.commands.some(
      (command) =>
        command.command === 'cargo' &&
        ['test', 'clippy', 'fmt'].some((subcommand) => command.args.includes(subcommand)),
    ),
  );
  const ui = findCommand(plan, 'js-ui-tests');
  assert.ok(ui, '根配置变更必须回退全部 UI 测试');
  assert.deepEqual(ui.args.slice(2), files.ui);
  assert.ok(idList.includes('build-ui'));
  assert.ok(idList.includes('check-ui-bundle'));
  assert.ok(idList.indexOf('build-ui') < idList.indexOf('check-ui-bundle'));
  const plugin = findCommand(plan, 'js-plugin-tests');
  if (plugin) {
    assert.ok(plugin.args.slice(1).filter((arg) => arg.endsWith('.test.mjs')).length < files.plugins.length);
  }
});

test('锁文件与 UI 预算脚本变更也触发 UI 构建与预算校验', () => {
  const files = listTestFiles();
  for (const file of [LOCKFILE, UI_BUDGET_SCRIPT]) {
    const plan = planImpact({ changedFiles: [file] });
    const ids = commandIds(plan);
    assert.ok(ids.includes('build-ui'), `${file} 应触发 UI 构建`);
    assert.ok(ids.includes('check-ui-bundle'), `${file} 应触发预算检查`);
    assert.ok(ids.indexOf('build-ui') < ids.indexOf('check-ui-bundle'));
  }
  const lockPlan = planImpact({ changedFiles: [LOCKFILE] });
  assert.deepEqual(findCommand(lockPlan, 'js-ui-tests').args.slice(2), files.ui);
});

test('readShellSource 的消费者把 src-tauri/src 下的真实源码当作依赖', () => {
  for (const [changed, expected] of [
    [
      repoPath('src-tauri', 'src', 'diskusage.rs'),
      [repoPath('ui', 'test', 'diskUsageAndChrome.test.js'), repoPath('ui', 'test', 'diskUsageTree.test.js')],
    ],
    [
      repoPath('src-tauri', 'src', 'commands.rs'),
      [
        repoPath('ui', 'test', 'skillEnable.test.js'),
        repoPath('ui', 'test', 'skillPackageToggle.test.js'),
        repoPath('ui', 'test', 'startWarning.test.js'),
      ],
    ],
    [RUST_TITLEBAR, [repoPath('scripts', 'titlebar-pulse.test.mjs')]],
  ]) {
    const plan = planImpact({ changedFiles: [changed] });
    const selected = new Set(
      plan.commands.flatMap((command) =>
        command.args.filter((arg) => arg.endsWith('.test.js') || arg.endsWith('.test.mjs')),
      ),
    );
    for (const file of expected) {
      assert.ok(selected.has(file), `${changed} 变更应命中 ${file}`);
    }
  }
});

test('smoke-pullstring 作为独立脚本入口进入计划，不混进 node --test', () => {
  for (const file of [SMOKE_TEST, RUST_TITLEBAR]) {
    const plan = planImpact({ changedFiles: [file] });
    const smoke = findCommand(plan, 'js-smoke-test');
    assert.ok(smoke, `${file} 变更应选中 smoke-pullstring`);
    assert.equal(smoke.command, process.execPath);
    assert.deepEqual(smoke.args, [SMOKE_TEST]);
    assert.ok(!smoke.args.includes('--test'));
  }
});

test('每条命令使用独立临时目录，成功和失败都回收', (t) => {
  const scratch = mkdtempSync(join(tmpdir(), 'xlink-verify-'));
  t.after(() => rmSync(scratch, { recursive: true, force: true }));
  const report = join(scratch, 'path');
  const script = `
    const fs = require('node:fs');
    const dir = require('node:os').tmpdir();
    if (![process.env.TEMP, process.env.TMP, process.env.TMPDIR].every(v => v === dir)) process.exit(99);
    fs.writeFileSync(process.argv[1], dir);
    fs.mkdtempSync(require('node:path').join(dir, 'xlink-leftover-'));
    process.exitCode = Number(process.argv[2]);
  `;
  for (const status of [0, 7]) {
    const result = runCommand({ command: process.execPath, args: ['-e', script, report, String(status)] });
    assert.equal(result.status, status);
    const dir = readFileSync(report, 'utf8');
    assert.notEqual(dir, tmpdir());
    assert.equal(existsSync(dir), false);
  }
});

test('git 不可用或不在仓库里时失败，不把空计划当成功', () => {
  const scratch = mkdtempSync(join(tmpdir(), 'dsh-xlink-impact-'));
  try {
    assert.throws(() => resolveChangedFiles({ root: scratch }), /git|枚举|比较基准/);

    // PATH 里找不到 git：CLI 必须以非 0 退出，不能写 js=false 后假装成功。
    const env = { ...process.env };
    for (const key of Object.keys(env)) if (key.toLowerCase() === 'path') delete env[key];
    env.PATH = scratch;
    const run = spawnSync(process.execPath, ['scripts/test-impact.mjs', '--plan'], {
      cwd: new URL('../', import.meta.url),
      encoding: 'utf8',
      env,
    });
    assert.notEqual(run.status, 0, 'git 不可用时 CLI 不能以 0 退出');
    assert.match(run.stderr, /git|枚举|比较基准/);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
});

test('空变更与未知文件不会悄悄跳过检查', () => {
  const empty = planImpact({ changedFiles: [] });
  assert.deepEqual(empty.commands, []);
  assert.deepEqual(empty.groups, { js: false, rust: false, windows: false });

  const unknown = planImpact({ changedFiles: [DOCS_UNKNOWN] });
  assert.deepEqual(commandIds(unknown), ['check-invariants']);
  assert.ok(unknown.commands[0].reason.includes(DOCS_UNKNOWN));
});

test('CLI --files ... --plan --json 冒烟输出结构化计划', () => {
  const cwd = new URL('../', import.meta.url);
  const run = (args) =>
    spawnSync(process.execPath, ['scripts/test-impact.mjs', ...args], { cwd, encoding: 'utf8' });

  const jsonRun = run(['--files', DOCS_README, '--plan', '--json']);
  assert.equal(jsonRun.status, 0, jsonRun.stderr);
  assert.equal(jsonRun.stderr, '');
  const plan = JSON.parse(jsonRun.stdout);
  assert.deepEqual(Object.keys(plan).sort(), ['base', 'changedFiles', 'commands', 'groups', 'incremental']);
  assert.equal(plan.base, null);
  assert.deepEqual(plan.changedFiles, [DOCS_README]);
  assert.deepEqual(plan.groups, { js: true, rust: false, windows: false });
  assert.equal(plan.commands.length, 1);
  for (const command of plan.commands) {
    assert.equal(typeof command.id, 'string');
    assert.ok(command.id.length > 0);
    assert.equal(typeof command.command, 'string');
    assert.ok(Array.isArray(command.args));
    assert.ok(command.args.every((arg) => typeof arg === 'string'));
    assert.equal(typeof command.reason, 'string');
    assert.ok(command.reason.length > 0);
  }
  assert.equal(plan.commands[0].id, 'check-invariants');

  const textRun = run(['--files', DOCS_README, '--plan']);
  assert.equal(textRun.status, 0, textRun.stderr);
  assert.match(textRun.stdout, /check-invariants/);
  assert.match(textRun.stdout, /原因：/);

  const emptyRun = run(['--files', '', '--plan', '--json']);
  assert.equal(emptyRun.status, 0, emptyRun.stderr);
  const emptyPlan = JSON.parse(emptyRun.stdout);
  assert.deepEqual(emptyPlan.changedFiles, []);
  assert.deepEqual(emptyPlan.commands, []);
});

test('--incremental 给 cargo 开增量编译并在计划里标出来', () => {
  const plan = planImpact({ changedFiles: [RUST_QUERY], group: 'rust', incremental: true });
  assert.equal(plan.incremental, true);
  const cwd = new URL('../', import.meta.url);
  const run = spawnSync(
    process.execPath,
    ['scripts/test-impact.mjs', '--files', RUST_QUERY, '--group', 'rust', '--plan', '--incremental'],
    { cwd, encoding: 'utf8' },
  );
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.stdout, /cargo 增量编译：开/);
});
