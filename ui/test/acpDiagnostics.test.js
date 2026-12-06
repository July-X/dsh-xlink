// ACP 状态卡：五项检查只读 acp_status 的现有字段；全部通过时收起，
// 有问题时自动展开并高亮第一项；动作按钮复用既有命令与入口。
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { computed, effectScope, nextTick, reactive, ref } from 'vue';
import {
  ACP_CLI_SUPPORT,
  ACP_DIAGNOSTIC_STATUS_LABELS,
  ACP_FAILURE_KIND_LABELS,
  approvedProjectName,
  buildAcpDiagnostics,
  compatibleKernelVersions,
  describeAcpLastFailure,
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

// 执行真实组件脚本，保留 ref / computed 语义；依赖替换成计数桩，用来验证
// 「切换失败不刷新、不吞错误」和「成功后重新读诊断与实例列表」。
function setupKernelSwitch({
  status = readyStatus,
  instances = [],
  activated = true,
  activateError = null,
} = {}) {
  const acpStore = reactive({ status, statusError: '', projectsError: '' });
  const instanceStore = reactive({ list: instances });
  const pageFamilies = reactive({ versions: 'dsh' });
  const store = reactive({ activePanel: 'overview', view: null });
  const running = ref(false);
  const loadingKeys = reactive(new Set());
  const calls = { activate: [], refresh: 0, loadInstances: 0 };
  const js = script.replace(/^import[\s\S]*?;\s*$/gm, '');
  const run = new Function(
    'computed', 'nextTick', 'ref', 'onMounted',
    'acpStore', 'checkAcp', 'chooseCliPath', 'forgetAllProjects', 'forgetProject', 'refreshAcpSettings',
    'ACP_DIAGNOSTIC_STATUS_LABELS', 'approvedProjectName', 'useAcpDiagnostics',
    'confirmDialog', 'isExclusiveBusy', 'isLoading',
    'instanceStore', 'loadInstances', 'pageFamilies', 'selectPageFamily',
    'activateVersion', 'openHarnessWindow', 'startWorkbench', 'store', 'workbenchActiveNow',
    `${js}\nreturn {
      switchKernelVersion,
      kernelSwitchError,
      kernelSwitchBlocked,
      kernelCandidateDisabled,
    };`,
  );
  const api = run(
    computed, nextTick, ref, () => {},
    acpStore, async () => true, async () => true, async () => true, async () => true,
    async () => { calls.refresh += 1; return acpStore.status; },
    ACP_DIAGNOSTIC_STATUS_LABELS, approvedProjectName, useAcpDiagnostics,
    async () => true, () => false, (key) => loadingKeys.has(key),
    instanceStore,
    async () => { calls.loadInstances += 1; return instances; },
    pageFamilies,
    async () => true,
    async (version, options) => {
      calls.activate.push(version);
      if (activateError) {
        options?.onError?.(activateError);
        return false;
      }
      return activated;
    },
    async () => true, async () => true, store, () => running.value,
  );
  return { ...api, calls, acpStore, instanceStore, running, loadingKeys };
}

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

test('最近一次失败按分类和时间显示，未知分类不冒充已知原因', () => {
  const failure = describeAcpLastFailure({ kind: 'connection', at: 1_700_000_000 });
  assert.equal(failure.kind, 'connection');
  assert.equal(failure.label, '连接中断');
  assert.match(failure.timeText, /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/);
  assert.equal(ACP_FAILURE_KIND_LABELS.quota, '额度用尽');
  assert.equal(describeAcpLastFailure({ kind: 'connection', at: 0 }).timeText, '');
  assert.equal(describeAcpLastFailure({ kind: 'unknown', at: 1_700_000_000 }), null);
  assert.equal(describeAcpLastFailure(null), null, '没有记录时不显示最近失败');
  const model = buildAcpDiagnostics({
    status: { ...readyStatus, lastFailure: { kind: 'rate_limit', at: 1_700_000_000 } },
  });
  assert.equal(model.allReady, true, '历史失败不影响当前环境判定');
  assert.equal(model.lastFailure.label, '请求受限');
  assert.match(template, /diagnostics\.lastFailure/);
  assert.match(template, /最近一次失败/);
});

test('出现待处理项时自动展开，按顺序高亮第一项；解除后收起', async () => {
  const status = ref(null);
  const error = ref('');
  const scope = effectScope();
  const state = scope.run(() => useAcpDiagnostics(() => status.value, () => error.value));
  try {
    assert.equal(state.open.value, false, '读取中默认收起');
    status.value = { ...readyStatus, loginState: 'needs_login' };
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

test('就绪态手动展开后，后续同态刷新不会被收起', async () => {
  const status = ref({ ...readyStatus });
  const scope = effectScope();
  const state = scope.run(() => useAcpDiagnostics(() => status.value));
  try {
    assert.equal(state.open.value, false);
    state.open.value = true;
    status.value = { ...readyStatus, approvedProjects: ['/home/tester/project-two'] };
    await nextTick();
    assert.equal(state.open.value, true, 'firstIssueKey 没变时用户的手动展开要保留');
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

test('版本号只在握手就绪时通过，旧候选 / 失效路径 / 握手失败都不误报，展示保持原样', () => {
  const ready = buildAcpDiagnostics({
    status: { ...readyStatus, cliVersion: 'v1.5.21' },
  });
  assert.equal(byKey(ready).cliVersion.status, 'pass');
  assert.equal(byKey(ready).cliVersion.summary, 'v1.5.21');

  const stub = buildAcpDiagnostics({
    status: { ...readyStatus, cliVersion: 'agy-stub 0.0.1' },
  });
  assert.equal(byKey(stub).cliVersion.status, 'pass');
  assert.equal(byKey(stub).cliVersion.summary, 'agy-stub 0.0.1');

  const detected = buildAcpDiagnostics({
    status: { ...readyStatus, state: 'detected', candidatePath: '/home/tester/bin/agy', cliVersion: '1.5.21' },
  });
  assert.equal(byKey(detected).cliVersion.status, 'warning', '候选待确认不能拿旧版本号通过');
  assert.match(byKey(detected).cliVersion.detail, /后端记录的版本是 1\.5\.21/);

  const incompatible = buildAcpDiagnostics({
    status: { ...readyStatus, state: 'incompatible', cliVersion: '1.5.21' },
  });
  assert.equal(byKey(incompatible).cliVersion.status, 'warning', '握手失败不能拿旧版本号通过');
  assert.match(byKey(incompatible).cliVersion.summary, /握手失败/);

  const missing = buildAcpDiagnostics({
    status: { ...readyStatus, state: 'missing', cliPath: null, cliVersion: '1.5.21' },
  });
  assert.equal(byKey(missing).cliVersion.status, 'warning', '路径失效不能拿旧版本号通过');
  assert.match(byKey(missing).cliVersion.summary, /路径失效/);

  const unchecked = buildAcpDiagnostics({
    status: { ...readyStatus, state: 'unchecked', cliVersion: '1.5.21' },
  });
  assert.equal(byKey(unchecked).cliVersion.status, 'warning', '未检测不能拿旧版本号通过');
});

test('登录、内核与授权各自给出对应入口，文案带原因', () => {
  const needsLogin = buildAcpDiagnostics({
    status: { ...readyStatus, loginState: 'needs_login' },
  });
  const login = byKey(needsLogin).login;
  assert.equal(login.status, 'fail');
  assert.deepEqual(login.actions.map((item) => item.id), ['login', 'check']);
  assert.equal(login.actions[0].label, '打开工作台完成登录');
  assert.match(login.detail, /需先启动工作台/);

  const unknownLogin = buildAcpDiagnostics({ status: { ...readyStatus, loginState: 'unknown' } });
  assert.deepEqual(byKey(unknownLogin).login.actions.map((item) => item.id), ['login', 'check']);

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

  const mixed = buildAcpDiagnostics({
    status: { ...readyStatus, loginState: 'unknown', kernelCompatible: false, kernelCompatibilityCode: 'version_too_old' },
  });
  assert.equal(mixed.firstIssueKey, 'kernel', '失败项要压过待验证的警告');

  const brokenKernel = buildAcpDiagnostics({
    status: {
      ...readyStatus,
      kernelCompatible: false,
      kernelCompatibilityCode: 'capability_missing',
      kernelCompatibilityReason: 'DSH 内核缺少 Gemini 所需的 Agent 预设能力。',
    },
  });
  const capability = byKey(brokenKernel).kernel;
  assert.equal(capability.status, 'fail');
  assert.equal(capability.summary, '内核能力缺失');
  assert.match(capability.detail, /缺少 Gemini/);
  assert.deepEqual(capability.actions.map((item) => item.id), ['kernel']);

  const noProjects = buildAcpDiagnostics({ status: { ...readyStatus, approvedProjects: [] } });
  const projects = byKey(noProjects).projects;
  assert.equal(projects.status, 'warning');
  assert.match(projects.summary, /尚未记住/);
  assert.deepEqual(projects.actions.map((item) => item.id), ['projects']);
  assert.equal(projects.actions[0].label, '查看授权项目');
});

test('登录结论跨重启显示上次验证时间，未知状态说明启动会自动检查', () => {
  const verifiedAt = Math.floor(new Date(2026, 11, 6, 18, 20).getTime() / 1000);
  const signed = byKey(buildAcpDiagnostics({
    status: { ...readyStatus, loginVerifiedAt: verifiedAt },
  })).login;
  assert.equal(signed.status, 'pass');
  assert.equal(signed.summary, '已登录');
  assert.equal(signed.detail, '上次验证：12月6日 18:20');

  const withoutTime = byKey(buildAcpDiagnostics({
    status: { ...readyStatus, loginVerifiedAt: null },
  })).login;
  assert.equal(withoutTime.status, 'pass');
  assert.equal(withoutTime.summary, '已登录');
  assert.equal(withoutTime.detail, '', '没有验证时间时不伪造「上次验证」');

  const unknown = byKey(buildAcpDiagnostics({
    status: { ...readyStatus, loginState: 'unknown', loginVerifiedAt: null },
  })).login;
  assert.equal(unknown.status, 'warning');
  assert.equal(unknown.summary, '登录状态待验证');
  assert.equal(
    unknown.detail,
    '暂时无法确认登录状态；启动时会自动检查，也可以点“重新检测”重试。',
  );
  assert.deepEqual(unknown.actions.map((item) => item.id), ['login', 'check']);

  const needsLogin = byKey(buildAcpDiagnostics({
    status: { ...readyStatus, loginState: 'needs_login', loginVerifiedAt: verifiedAt },
  })).login;
  assert.equal(needsLogin.status, 'fail');
  assert.equal(needsLogin.summary, '需要登录');
  assert.match(needsLogin.detail, /需先启动工作台/);
  assert.deepEqual(needsLogin.actions.map((item) => item.id), ['login', 'check']);
});

test('内核不兼容时只列本机已安装且兼容的版本，实例名来自 list_instances', () => {
  const status = {
    ...readyStatus,
    kernelCompatible: false,
    kernelCompatibilityCode: 'version_too_old',
    kernelCompatibilityReason: 'DSH 内核 0.2.2 低于最低版本 0.2.3-alpha.3。',
    kernelMinVersion: '0.2.3-alpha.3',
    kernelVersions: [
      { version: '0.2.3-alpha.4', active: false, compatible: true },
      { version: '0.2.3-alpha.3', active: false, compatible: true },
      { version: '0.2.2', active: true, compatible: false, code: 'version_too_old', reason: '过旧' },
    ],
  };
  const instances = [
    {
      record: { id: 'default', label: '默认实例', kernel_family: 'dsh', kernel_version: '0.2.3-alpha.4' },
      is_default: true,
    },
    { record: { id: 'old', kernel_family: 'dsh', kernel_version: '0.2.2' } },
    { record: { id: 'mini', kernel_family: 'mcode', kernel_version: '0.9.0' } },
    { record: { id: 'empty', kernel_family: 'dsh' } },
  ];
  const kernel = byKey(buildAcpDiagnostics({ status, instances })).kernel;
  assert.equal(kernel.status, 'fail');
  assert.deepEqual(kernel.candidates.map((item) => item.version), [
    '0.2.3-alpha.4', '0.2.3-alpha.3',
  ]);
  assert.deepEqual(kernel.candidates[0].instances, ['默认实例']);
  assert.deepEqual(kernel.candidates[1].instances, []);
  assert.deepEqual(kernel.actions.map((item) => item.id), ['kernel']);
  assert.equal(kernel.actions[0].label, '内核版本页');
  assert.match(kernel.detail, /下方/);

  const direct = compatibleKernelVersions(status, instances);
  assert.deepEqual(direct.map((item) => item.version), ['0.2.3-alpha.4', '0.2.3-alpha.3']);
  assert.deepEqual(compatibleKernelVersions({ kernelVersions: [] }), []);
});

test('没有已安装兼容版本时给出升级内核入口，并带出最低版本', () => {
  const status = {
    ...readyStatus,
    kernelCompatible: false,
    kernelCompatibilityCode: 'capability_missing',
    kernelCompatibilityReason: 'DSH 内核缺少 Gemini 所需的 Agent 预设能力。',
    kernelMinVersion: '0.2.3-alpha.3',
    kernelVersions: [
      {
        version: '0.2.3-alpha.4',
        active: true,
        compatible: false,
        code: 'capability_missing',
        reason: '缺少能力',
      },
    ],
  };
  const kernel = byKey(buildAcpDiagnostics({ status })).kernel;
  assert.deepEqual(kernel.candidates, []);
  assert.deepEqual(kernel.actions.map((item) => item.id), ['kernel']);
  assert.equal(kernel.actions[0].label, '升级内核');
  assert.match(kernel.detail, /0\.2\.3-alpha\.3/);
  assert.match(kernel.detail, /内核版本/);
  assert.match(script, /store\.activePanel = 'versions'/);
});

test('CLI 版本显示检测值与未设最低版本时的已验证区间', () => {
  const cli = byKey(buildAcpDiagnostics({ status: readyStatus })).cliVersion;
  assert.equal(cli.status, 'pass');
  assert.equal(cli.summary, '1.5.21');
  assert.match(cli.detail, /支持区间/);
  assert.equal(ACP_CLI_SUPPORT.range, '未设最低版本');
  assert.ok(cli.detail.includes(ACP_CLI_SUPPORT.verified));
  assert.match(cli.detail, /握手/);

  // 旧版本号只能作为记录展示，不拿它把未通过检测的项染绿。
  const missing = byKey(buildAcpDiagnostics({
    status: { ...readyStatus, state: 'missing', cliPath: null, cliVersion: '1.5.21' },
  })).cliVersion;
  assert.equal(missing.status, 'warning');
  assert.match(missing.detail, /支持区间/);
  assert.match(missing.detail, /1\.5\.21/);
});

test('兼容版本切换失败保留可见错误，成功后重新读诊断与实例列表', async () => {
  const status = {
    ...readyStatus,
    kernelCompatible: false,
    kernelCompatibilityCode: 'version_too_old',
    kernelCompatibilityReason: 'DSH 内核 0.2.2 低于最低版本 0.2.3-alpha.3。',
    kernelMinVersion: '0.2.3-alpha.3',
    kernelVersions: [
      { version: '0.2.3-alpha.4', active: false, compatible: true },
    ],
  };

  const failed = setupKernelSwitch({ status, activated: false });
  await failed.switchKernelVersion('0.2.3-alpha.4');
  assert.deepEqual(failed.calls.activate, ['0.2.3-alpha.4']);
  assert.equal(failed.calls.refresh, 0, '失败不能假装已经刷新到新状态');
  assert.equal(failed.calls.loadInstances, 0);
  assert.match(failed.kernelSwitchError.value, /未完成/);

  const switched = setupKernelSwitch({ status, activated: true });
  await switched.switchKernelVersion('0.2.3-alpha.4');
  assert.deepEqual(switched.calls.activate, ['0.2.3-alpha.4']);
  assert.equal(switched.calls.refresh, 1);
  assert.equal(switched.calls.loadInstances, 1);
  assert.equal(switched.kernelSwitchError.value, '');

  const blocked = setupKernelSwitch({ status, activated: true });
  blocked.running.value = true;
  await blocked.switchKernelVersion('0.2.3-alpha.4');
  assert.deepEqual(blocked.calls.activate, [], '工作台运行或忙时不允许发起切换');

  const failedWithReason = setupKernelSwitch({
    status,
    activateError: new Error('实例 default 正被另一个壳占用，拒绝切换内核'),
  });
  await failedWithReason.switchKernelVersion('0.2.3-alpha.4');
  assert.match(failedWithReason.kernelSwitchError.value, /实例 default 正被另一个壳占用/);
  assert.doesNotMatch(
    failedWithReason.kernelSwitchError.value,
    /请先停止工作台后再试/,
    '非「工作台未停」类错误不能套用停止工作台的提示',
  );
});

test('切换中的按钮只保留 loading，不再叠 disabled', () => {
  const state = setupKernelSwitch({ status: readyStatus });
  state.running.value = true;
  state.loadingKeys.add('activate:0.2.3-alpha.4');
  assert.equal(state.kernelCandidateDisabled('0.2.3-alpha.4'), false, '当前切换项只显示 loading');
  assert.equal(state.kernelCandidateDisabled('0.2.3-alpha.3'), true, '其它候选仍禁用');
  state.running.value = false;
  assert.equal(state.kernelCandidateDisabled('0.2.3-alpha.3'), false);
});

test('模板渲染兼容版本与切换错误，切换按钮带 loading 并复用现有动作', () => {
  assert.match(template, /check\.candidates/);
  assert.match(template, /@click="switchKernelVersion\(candidate\.version\)"/);
  assert.match(template, /:loading="isLoading\('activate:' \+ candidate\.version\)"/);
  assert.match(template, /:disabled="kernelCandidateDisabled\(candidate\.version\)"/);
  assert.match(template, /kernelSwitchError/);
  assert.match(template, /role="alert"/);
  assert.match(template, /candidate\.instances\.join\('、'\)/);
  assert.match(script, /activateVersion\(version, \{/);
  assert.match(script, /onError:/);
  assert.match(script, /loadInstances/);
  assert.match(script, /await refreshAcpSettings\(\)/);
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
  assert.match(script, /checkAcp\(path \|\| acpStore\.status\?\.cliPath\)/);
  assert.match(script, /chooseCliPath/);
  assert.match(script, /refreshAcpSettings/);
  for (const id of ['retry', 'check', 'chooseCli', 'login', 'kernel', 'projects']) {
    assert.match(script, new RegExp(`\\n  ${id}:`), `动作 ${id} 没有对应处理`);
  }
  assert.match(logic, /const open = ref\(false\)/);
  for (const label of ['CLI 路径', 'CLI 版本', '登录状态', '内核兼容', '授权项目']) {
    assert.ok(logic.includes(label), `缺少检查项：${label}`);
  }
  for (const label of ['选择 CLI', '重新检测', '确认路径', '打开工作台完成登录', '升级内核', '内核版本页', '查看授权项目']) {
    assert.ok(logic.includes(label), `缺少动作：${label}`);
  }
});

test('授权项目名取路径最后一段，根路径原样保留', () => {
  assert.equal(approvedProjectName('/home/tester/project'), 'project');
  assert.equal(approvedProjectName('/home/tester/project/'), 'project');
  assert.equal(approvedProjectName('C:\\work\\demo'), 'demo');
  assert.equal(approvedProjectName('\\\\?\\C:\\work\\demo'), 'demo');
  assert.equal(approvedProjectName('/'), '/');
  assert.equal(approvedProjectName(''), '');
});

test('授权区逐项渲染与单项移除，保留清除全部和空态', () => {
  assert.match(template, /v-for="project in approvedProjects"/);
  assert.match(template, /:key="project"/);
  assert.match(template, /:title="project"/);
  assert.match(template, /approvedProjectName\(project\)/);
  assert.match(template, /@click="removeProject\(project\)"/);
  assert.match(template, /@click="clearProjects"/);
  assert.match(template, /清除全部/);
  assert.match(template, /还没有记住任何项目的授权/);
  assert.match(template, /下次使用 Gemini 工具时会重新请求授权/);
  assert.match(script, /forgetProject/);
  assert.match(script, /forgetAllProjects/);
  assert.match(template, /acpStore\.projectsError/);
  // 两个移除入口各自保留确认，不能靠 checkSettingsCli 里那处 confirmDialog 蒙混过关。
  const removeImpl = script.slice(
    script.indexOf('async function removeProject('),
    script.indexOf('async function clearProjects('),
  );
  const clearImpl = script.slice(
    script.indexOf('async function clearProjects('),
    script.indexOf('const ACTION_HANDLERS'),
  );
  assert.ok(removeImpl.length > 0 && clearImpl.length > 0, '找不到移除函数的实现片段');
  for (const [name, body, action] of [
    ['removeProject', removeImpl, 'forgetProject(project)'],
    ['clearProjects', clearImpl, 'forgetAllProjects()'],
  ]) {
    const confirm = body.indexOf('confirmDialog');
    const remove = body.indexOf(action);
    assert.ok(confirm >= 0 && remove > confirm, `${name} 必须先确认再执行移除`);
  }
});
