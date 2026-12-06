// ACP 状态卡：五项检查只读 acp_status 的现有字段；全部通过时收起，
// 有问题时自动展开并高亮第一项；动作按钮复用既有命令与入口。
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { effectScope, nextTick, ref } from 'vue';
import {
  ACP_DIAGNOSTIC_STATUS_LABELS,
  buildAcpDiagnostics,
  useAcpDiagnostics,
} from '../src/acp/diagnostics.js';

const require = createRequire(import.meta.url);
const { parse } = require(require.resolve('@vue/compiler-sfc', { paths: [require.resolve('vue')] }));

const source = readFileSync(new URL('../src/acp/GeminiDiagnostics.vue', import.meta.url), 'utf8');
const logic = readFileSync(new URL('../src/acp/diagnostics.js', import.meta.url), 'utf8');
const { descriptor } = parse(source);
const script = descriptor.scriptSetup.content;
const template = descriptor.template.content;

const readyStatus = {
  enabled: true,
  state: 'ready',
  cliPath: '/home/tester/.local/bin/agy',
  cliVersion: '1.5.21',
  candidatePath: null,
  loginState: 'signed_in',
  kernelVersion: '0.2.3-alpha.3',
  kernelCompatible: true,
  kernelCompatibilityCode: null,
  kernelCompatibilityReason: null,
  approvedProjects: ['/home/tester/project'],
};

const byKey = (model) => Object.fromEntries(model.checks.map((item) => [item.key, item]));

test('五项检查全部通过时显示全部就绪，默认收起', () => {
  const model = buildAcpDiagnostics({ status: readyStatus });
  assert.equal(model.checks.length, 5);
  assert.deepEqual(model.checks.map((item) => item.key), [
    'cliPath', 'cliVersion', 'login', 'kernel', 'projects',
  ]);
  assert.ok(model.checks.every((item) => item.status === 'pass'));
  assert.equal(model.allReady, true);
  assert.equal(model.issueCount, 0);
  assert.equal(model.firstIssueKey, '');
  assert.equal(model.headline, '全部就绪');
  assert.equal(ACP_DIAGNOSTIC_STATUS_LABELS.pass, '通过');
});

test('出现待处理项时自动展开，按顺序高亮第一项；解除后收起', async () => {
  const status = ref(null);
  const error = ref('');
  const scope = effectScope();
  const state = scope.run(() => useAcpDiagnostics(() => status.value, () => error.value));
  try {
    assert.equal(state.open.value, false, '读取中默认收起');
    status.value = { ...readyStatus, state: 'needs_login', loginState: 'needs_login' };
    await nextTick();
    assert.equal(state.open.value, true, '登录失败要自动展开');
    assert.equal(state.model.value.firstIssueKey, 'login');
    assert.equal(byKey(state.model.value).login.status, 'fail');

    status.value = { ...readyStatus, approvedProjects: [] };
    await nextTick();
    assert.equal(state.open.value, true, '授权缺失也要保持展开');
    assert.equal(state.model.value.firstIssueKey, 'projects');

    status.value = readyStatus;
    await nextTick();
    assert.equal(state.open.value, false, '全部解除后跟着收起');
  } finally {
    scope.stop();
  }
});

test('CLI 缺失排在第一项并同时给出重新检测与选择 CLI，候选路径改成确认动作', () => {
  const missing = {
    ...readyStatus,
    state: 'missing',
    cliPath: null,
    cliVersion: null,
    loginState: 'unknown',
    approvedProjects: [],
  };
  const model = buildAcpDiagnostics({ status: missing });
  assert.equal(model.firstIssueKey, 'cliPath');
  const cli = byKey(model).cliPath;
  assert.equal(cli.status, 'fail');
  assert.deepEqual(cli.actions.map((item) => item.id), ['check', 'chooseCli']);
  assert.equal(cli.actions.find((item) => item.id === 'check').label, '重新检测');
  assert.match(cli.detail, /安装官方 CLI/);

  const detected = buildAcpDiagnostics({
    status: { ...missing, state: 'detected', candidatePath: '/home/tester/bin/agy' },
  });
  assert.equal(byKey(detected).cliPath.actions.find((item) => item.id === 'check').label, '确认路径');
  assert.match(byKey(detected).cliPath.detail, /agy/);
});

test('登录、内核与授权各自给出对应入口，文案带原因', () => {
  const needsLogin = buildAcpDiagnostics({
    status: { ...readyStatus, loginState: 'needs_login' },
  });
  const login = byKey(needsLogin).login;
  assert.equal(login.status, 'fail');
  assert.deepEqual(login.actions.map((item) => item.id), ['login']);
  assert.equal(login.actions[0].label, '打开工作台完成登录');

  const oldKernel = buildAcpDiagnostics({
    status: {
      ...readyStatus,
      kernelCompatible: false,
      kernelCompatibilityCode: 'version_too_old',
      kernelCompatibilityReason: 'DSH 内核 0.1.9 过旧，至少需要 0.2.3-alpha.3。',
    },
  });
  const kernel = byKey(oldKernel).kernel;
  assert.equal(kernel.status, 'fail');
  assert.equal(kernel.summary, '内核版本过旧');
  assert.match(kernel.detail, /至少需要/);
  assert.deepEqual(kernel.actions.map((item) => item.id), ['kernel']);

  const noProjects = buildAcpDiagnostics({ status: { ...readyStatus, approvedProjects: [] } });
  const projects = byKey(noProjects).projects;
  assert.equal(projects.status, 'warning');
  assert.match(projects.summary, /尚未记住/);
  assert.deepEqual(projects.actions.map((item) => item.id), ['projects']);
  assert.equal(projects.actions[0].label, '查看授权项目');
});

test('状态读取失败时给出重试入口，而不是把五项画成通过', () => {
  const model = buildAcpDiagnostics({ status: null, statusError: '读取 Gemini 状态失败：连接已断开' });
  assert.equal(model.headline, '状态读取失败');
  assert.equal(model.firstIssueKey, 'cliPath');
  assert.equal(byKey(model).cliPath.status, 'fail');
  assert.match(byKey(model).cliPath.detail, /连接已断开/);
  assert.deepEqual(byKey(model).cliPath.actions.map((item) => item.id), ['retry', 'chooseCli']);
});

test('模板按 firstIssueKey 高亮，折叠头与授权入口接真实状态和动作', () => {
  assert.match(template, /:aria-expanded="diagnosticsOpen"/);
  assert.match(template, /v-show="diagnosticsOpen"/);
  assert.match(template, /v-for="check in diagnostics\.checks"/);
  assert.match(template, /'is-attention': check\.key === diagnostics\.firstIssueKey/);
  assert.match(template, /v-for="item in check\.actions"/);
  assert.match(template, /@click="runAction\(item\.id\)"/);
  assert.match(template, /id="gemini-approved-projects"/);
  assert.match(template, /approvedProjectCount/);
  assert.match(script, /useAcpDiagnostics/);
  assert.match(script, /openHarnessWindow/);
  assert.match(script, /store\.activePanel = 'versions'/);
  assert.match(script, /confirmDialog/);
  assert.match(script, /checkAcp/);
  assert.match(script, /chooseCliPath/);
  for (const id of ['retry', 'check', 'chooseCli', 'login', 'kernel', 'projects']) {
    assert.match(script, new RegExp(`\\n  ${id}:`), `动作 ${id} 没有对应处理`);
  }
  assert.match(logic, /const open = ref\(false\)/);
  for (const label of ['CLI 路径', 'CLI 版本', '登录状态', '内核兼容', '授权项目']) {
    assert.ok(logic.includes(label), `缺少检查项：${label}`);
  }
  for (const label of ['选择 CLI', '重新检测', '确认路径', '打开工作台完成登录', '切换内核', '查看授权项目']) {
    assert.ok(logic.includes(label), `缺少动作：${label}`);
  }
});
