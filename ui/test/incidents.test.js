import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  incidentBannerTitle,
  incidentCause,
  incidentCauseLabel,
  incidentDestination,
  incidentDestinationLabel,
  incidentHealthKindLabel,
  incidentHealthPlainText,
  incidentHealthSections,
  incidentRunId,
  bundleRouteMembers,
  incidentFailureDetail,
  incidentPriorCrashText,
  incidentTitle,
} from '../src/incidents/incidents.js';

// Rust 侧 guard.rs 会产出 cause = "env"（端口被占用 / 权限 / 磁盘等环境类失败）。
// 前端两个组件此前各自维护一份白名单，都漏了 env，于是后端给出的明确环境原因在面板上
// 回落成「暂未能归因」，把用户引向插件与内核重装（P2-3/P2-4 的文案修复只在后端生效）。
test('环境类事故是头等归因，不再回落成「暂未能归因」', () => {
  const env = { cause: 'env', message: '工作台无法启动：内核进程没有被拉起来：端口被占用' };
  assert.equal(incidentCause(env), 'env');
  assert.match(incidentTitle(env), /本地运行环境异常/);
  assert.match(incidentCauseLabel(env), /本地运行环境问题/);
  assert.doesNotMatch(incidentTitle(env), /暂未定位到具体原因/);
  assert.doesNotMatch(incidentCauseLabel(env), /暂未定位到具体原因/);
});

test('每种已知归因都有自己的标题与判断标签', () => {
  const causes = ['plugin', 'kernel', 'kernel-boot', 'frontend', 'env', 'crash', 'unknown'];
  const titles = causes.map((cause) => incidentTitle({ cause }));
  const labels = causes.map((cause) => incidentCauseLabel({ cause }));
  assert.equal(new Set(titles).size, causes.length, '标题不能重复');
  assert.equal(new Set(labels).size, causes.length, '判断标签不能重复');
  assert.equal(incidentTitle({ cause: 'unknown' }), '工作台异常：暂未定位到具体原因');
});

test('内核启动顺序未就绪单独成类，不与「内核组件出错」混为一谈', () => {
  // 两者归因都是内核，但第一动作不同：一个是刷新工作台多半就好了，一个是查
  // 日志 / 换版本。混成一条，「先刷新」就会被稀释成又一条泛泛建议。
  const boot = { cause: 'kernel-boot' };
  assert.equal(incidentCause(boot), 'kernel-boot');
  assert.match(incidentTitle(boot), /初始化顺序异常/);
  assert.match(incidentCauseLabel(boot), /非插件问题/);
  assert.doesNotMatch(incidentCauseLabel(boot), /暂未定位到具体原因/);
  assert.equal(incidentDestination(boot), 'versions', '落点仍是内核版本页');
});

test('老记录缺 cause 时按嫌疑对象回退，未知取值回落到 unknown', () => {
  assert.equal(incidentCause({ suspects: [{ kind: 'plugin' }] }), 'plugin');
  assert.equal(incidentCause({ suspects: [{ kind: 'kernel' }] }), 'kernel');
  assert.equal(incidentCause({ suspects: [] }), 'unknown');
  assert.equal(incidentCause(null), '');
  // 后端将来新增归因值时，前端必须显示成「暂未定位到具体原因」而不是空白。
  assert.equal(incidentCause({ cause: 'brand-new-cause' }), 'unknown');
  assert.equal(incidentTitle({ cause: 'brand-new-cause' }), '工作台异常：暂未定位到具体原因');
});

test('安全模式恢复与横幅标题各走各的口径', () => {
  assert.equal(incidentTitle({ recovered: true, cause: 'plugin' }), '已在安全模式下启动工作台');
  assert.match(incidentBannerTitle({ cause: 'frontend' }), /界面出现异常（页面可正常使用）/);
  assert.match(incidentBannerTitle({ cause: 'env' }), /本地运行环境异常/);
  assert.equal(incidentBannerTitle({ cause: 'kernel' }), '安全恢复已生效');
});

test('内核意外退出有独立归因，并透出稳定原因代码与阶段', () => {
  const crash = {
    cause: 'crash',
    reason_code: 'unexpected_kernel_exit',
    failure_stage: 'running',
    message: '内核意外退出',
  };
  assert.equal(incidentCause(crash), 'crash');
  assert.match(incidentTitle(crash), /内核意外退出/);
  assert.match(incidentBannerTitle(crash), /内核意外退出/);
  assert.match(incidentCauseLabel(crash), /运行中意外退出/);
  assert.equal(incidentDestination(crash), 'versions');
  assert.equal(
    incidentFailureDetail(crash),
    '阶段：running · 原因代码：unexpected_kernel_exit'
  );
  assert.equal(incidentFailureDetail({ cause: 'env' }), '', '旧事故没有结构化字段时不显示空标签');
  const modal = readFileSync('ui/src/incidents/IncidentModal.vue', 'utf8');
  assert.match(modal, /incidentFailureDetail\(incident\.value\)/);
  assert.match(modal, /\{\{ failureDetail \}\}/);
});

test('失败事故携带的上一轮崩溃摘要在弹层和概览横幅都实际渲染', () => {
  const failure = {
    cause: 'env',
    prior_crash: {
      message: '内核进程在运行中意外退出（pid 42）',
      reason_code: 'unexpected_kernel_exit',
      failure_stage: 'running',
      log_path: '~/logs/kernel.log',
      at: 1700000000,
    },
  };
  const priorText = incidentPriorCrashText(failure);
  assert.ok(priorText.startsWith('内核进程在运行中意外退出（pid 42）；时间：'), priorText);
  assert.match(priorText, /时间：\d{4}-\d{2}-\d{2} \d{2}:\d{2}/);
  assert.ok(
    priorText.includes('阶段：running · 原因代码：unexpected_kernel_exit'),
    priorText
  );
  assert.ok(priorText.includes('日志：~/logs/kernel.log'), priorText);
  assert.equal(incidentPriorCrashText({ cause: 'env' }), '', '没有 prior_crash 时不渲染空行');
  assert.equal(incidentPriorCrashText(null), '');
  assert.equal(
    incidentPriorCrashText({ prior_crash: { message: '仅消息' } }),
    '仅消息',
    '旧记录缺时间/日志字段时不补空占位'
  );
  const modal = readFileSync('ui/src/incidents/IncidentModal.vue', 'utf8');
  assert.match(modal, /incidentPriorCrashText\(incident\.value\)/);
  assert.match(modal, /\{\{ priorCrashText \}\}/);
  assert.match(modal, /上一次内核意外退出/);
  const overview = readFileSync('ui/src/shell/OverviewPanel.vue', 'utf8');
  assert.match(overview, /incidentPriorCrashText\(store\.lastIncident\)/);
  assert.match(overview, /\{\{ guardPriorCrash \}\}/);
  assert.match(overview, /上一次内核意外退出/);
});

test('环境类事故的下一步是设置页，而不是内核版本页', () => {
  // 端口占用/权限问题的出路在设置页与日志，去内核版本页会把用户引向重装内核。
  assert.equal(incidentDestination({ cause: 'env' }), 'settings');
  assert.equal(incidentDestinationLabel('settings'), '前往设置页');
  assert.equal(incidentDestination({ cause: 'plugin' }), 'plugins');
  assert.equal(incidentDestination({ cause: 'plugin', recovered: true }, 2), 'plugins');
  assert.equal(incidentDestination({ cause: 'unknown' }), 'versions');
  assert.equal(incidentDestination({ cause: 'kernel' }), 'versions');
  // 有插件被隔离时永远先去插件页，即使归因是别的（隔离本身要用户裁决）。
  assert.equal(incidentDestination({ cause: 'env' }, 1), 'plugins');
  assert.equal(incidentDestinationLabel('versions'), '前往内核版本页');
});

test('两个组件共用同一份归因口径，不再各写一份白名单', () => {
  for (const file of ['ui/src/shell/OverviewPanel.vue', 'ui/src/incidents/IncidentModal.vue']) {
    const source = readFileSync(file, 'utf8');
    // 判据是「从共享层取归因口径」，不是「从哪个目录取」——ui/src 按模块重组后
    // 目录会变，把路径写进断言只会让重组变成测试失败。
    assert.match(source, /from '[^']*incidents\.js'/, `${file} 必须从共享层取归因口径`);
    // 白名单如果又抄回组件里，这里立刻变红（这正是当初漏掉 env 的形态）。
    assert.doesNotMatch(
      source,
      /'plugin',\s*'kernel',\s*'frontend'/,
      `${file} 又出现了本地 cause 白名单，请改用 incidents.js`,
    );
  }
});

test('自检类型印成人话，后端新增的字面量原样透出而不是空白', () => {
  assert.equal(incidentHealthKindLabel('bundle-load-failure'), '前端界面资源加载失败');
  assert.equal(incidentHealthKindLabel('runtime-error'), '运行时错误');
  assert.equal(incidentHealthKindLabel('unhandled-rejection'), '未捕获的异步异常');
  assert.equal(incidentHealthKindLabel('blank'), '页面空白（未显示内容）');
  assert.equal(incidentHealthKindLabel('brand-new-kind'), 'brand-new-kind');
  assert.equal(incidentHealthKindLabel(''), '');
});

test('组合路由里的包名被拆出来给人看', () => {
  // 真实事故形态：一行 57 个成员的组合地址，此前整段塞进一个 <pre>，没人读得动。
  const combo =
    'http://127.0.0.1:3090/plugins/??@deepseek-ai/dsh-client-ui-open-in-app/client.js,' +
    '@deepseek-ai/dsh-api-gateway/client.js,dsh-opencode-session/client.js&rev=1473b6fd8f68';
  assert.deepEqual(bundleRouteMembers(combo), [
    '@deepseek-ai/dsh-client-ui-open-in-app',
    '@deepseek-ai/dsh-api-gateway',
    'dsh-opencode-session',
  ]);
  // 单资源形态（内核回退到自己的一个资源 URL 时）同样要认。
  assert.deepEqual(bundleRouteMembers('http://127.0.0.1:3090/plugins/dsh-sidebar/client.chat.js?rev=ab'), [
    'dsh-sidebar',
  ]);
  // 重复出现只保留一份，顺序按首次出现。
  assert.deepEqual(bundleRouteMembers(`${combo}\n${combo}`).length, 3);
  assert.deepEqual(bundleRouteMembers(''), []);
  assert.deepEqual(bundleRouteMembers(null), []);
  assert.deepEqual(bundleRouteMembers('at RootOutlet (http://127.0.0.1:3090/plugins/:148814:26)'), []);
});

test('证据分段把最有用的一项顶出来，其余原样保留', () => {
  const health = {
    kind: 'bundle-load-failure',
    message:
      '内核客户端模块 bundle 加载失败：http://127.0.0.1:3090/plugins/??dsh-a/client.js,dsh-b/client.js&rev=1',
    stack: 'http://127.0.0.1:3090/plugins/??dsh-a/client.js,dsh-b/client.js&rev=1',
    page_url: 'http://127.0.0.1:3090/',
  };
  const sections = incidentHealthSections(health);
  assert.deepEqual(
    sections.map((section) => section.label),
    ['类型', '涉及插件模块（2 个）', '详细堆栈', '页面']
  );
  assert.equal(sections[0].text, '前端界面资源加载失败');
  assert.deepEqual(sections[1].members, ['dsh-a', 'dsh-b']);
  // 消息只是「前缀 + 那个地址」，地址已单列成一节、证据里也原样在，不重复印。
  assert.equal(sections.some((section) => section.label === '错误信息'), false);
  assert.deepEqual(incidentHealthSections(null), []);
});

test('普通运行时错误的「消息」不会被这条去重规则吃掉', () => {
  const sections = incidentHealthSections({
    kind: 'runtime-error',
    message: '组件初始化失败',
    stack: 'Error: 组件初始化失败\n    at mount (http://127.0.0.1:3090/plugins/ghost/main.js:1:1)',
    page_url: 'http://127.0.0.1:3090/',
  });
  assert.deepEqual(
    sections.map((section) => section.label),
    ['类型', '错误信息', '详细堆栈', '页面']
  );
  assert.equal(sections[1].text, '组件初始化失败');
});

test('复制证据给出的是分段后的完整文本', () => {
  const text = incidentHealthPlainText({
    kind: 'bundle-load-failure',
    message: '加载失败：http://127.0.0.1:3090/plugins/??dsh-a/client.js&rev=1',
    stack: 'http://127.0.0.1:3090/plugins/??dsh-a/client.js&rev=1',
    page_url: 'http://127.0.0.1:3090/',
  });
  assert.match(text, /类型：前端界面资源加载失败/);
  assert.match(text, /涉及插件模块（1 个）：dsh-a/);
  assert.match(text, /页面：http:\/\/127\.0\.0\.1:3090\//);
  assert.equal(incidentHealthPlainText(null), '');
});

test('事故关联的启动记录 id 只在真有记录时给出', () => {
  // 运行期事故（页面自检上报）没有对应的启动记录：此时「查看启动诊断」
  // 只能打开「最近一条启动」，那可能是另一次**成功**启动——2026-10-18
  // 实机截图里事故面板旁边就摆着一条 success 的时间线。
  assert.equal(incidentRunId(null), '');
  assert.equal(incidentRunId({ cause: 'kernel-boot' }), '');
  assert.equal(incidentRunId({ runId: 'run-20261018-183941-5a7d' }), 'run-20261018-183941-5a7d');
  // 类型不对时一律当没有：id 会进查询串，`[object Object]` 是一次无意义请求。
  assert.equal(incidentRunId({ runId: 42 }), '');
  assert.equal(incidentRunId({ runId: { id: 'x' } }), '');
});

test('「查看启动诊断」只在这桩事故有启动记录时出现', () => {
  const overview = readFileSync('ui/src/shell/OverviewPanel.vue', 'utf8');
  // 横幅：按钮必须由关联记录 id 门控，并在动作里再判一次空值。
  assert.match(
    overview,
    /<el-button\s+v-if="linkedRunId"[^>]*@click="openStartupRun"/,
    '概览横幅的「查看启动诊断」没有被 linkedRunId 门控——运行期事故会打开另一次成功的启动',
  );
  assert.match(overview, /const linkedRunId = computed\(\(\) => incidentRunId\(/);

  const modal = readFileSync('ui/src/incidents/IncidentModal.vue', 'utf8');
  assert.match(
    modal,
    /<el-button\s+v-if="runId"[^>]*@click="openStartupRun"/,
    '事故面板的「查看启动诊断」没有被 runId 门控',
  );
  assert.match(modal, /const runId = computed\(\(\) => incidentRunId\(/);

  // 两个入口都用共享层的 `incidentRunId` 取 id，不许各自猜字段名——
  // 这里曾按 camelCase 读后端实际发 snake_case 的字段，取到的永远是 undefined。
  for (const file of ['ui/src/shell/OverviewPanel.vue', 'ui/src/incidents/IncidentModal.vue']) {
    const source = readFileSync(file, 'utf8');
    assert.match(source, /incidentRunId\(/, `${file} 必须从 incidents.js 取关联记录 id`);
  }
});
