import assert from 'node:assert/strict';
import test from 'node:test';
import { statusView } from './lib/ipc-fixtures.mjs';

const deferred = () => {
  let resolve;
  const promise = new Promise((res) => {
    resolve = res;
  });
  return { promise, resolve };
};

const status = (quarantined) =>
  statusView({
    kernel: { running: false, active: '0.1.1', active_installed: true, installed: ['0.1.1'] },
    node: { ok: true, path: '/node', version: '22.19.0' },
    settings: { port: 3090, profile: 'web' },
    shell_version: '0.1.1-rc.10',
    quarantined,
    last_incident: {
      recovered: true,
      message: '安全模式',
      suspects: [],
    },
  });

const initialStatus = status([]);
const staleStatus = status([{ id: 'dsh-flowglass', name: 'dsh-flowglass' }]);
const freshStatus = status([]);
const stalePoll = deferred();
const freshRefresh = deferred();
let statusCalls = 0;

const core = {
  invoke(command) {
    if (command === 'get_status') {
      statusCalls += 1;
      if (statusCalls === 1) return Promise.resolve(initialStatus);
      if (statusCalls === 2) return stalePoll.promise;
      if (statusCalls === 3) return freshRefresh.promise;
      throw new Error('unexpected get_status call');
    }
    if (command === 'plugin_status') return Promise.resolve({ rows: [] });
    if (command === 'skill_status') return Promise.resolve({ rows: [] });
    throw new Error(`unexpected command: ${command}`);
  },
  Channel: class {
    onmessage = null;
  },
};

globalThis.window = { __TAURI__: { core }, navigator: { userAgent: 'node' } };
globalThis.document = {
  hidden: false,
  createElement: () => ({}),
  createElementNS: () => ({}),
  createTextNode: () => ({}),
  createComment: () => ({}),
  querySelector: () => null,
  addEventListener() {},
  removeEventListener() {},
  body: { classList: { toggle() {} } },
};

test('fresh refresh waits for the old flight and then reads status again', async () => {
  const { store, refreshAll } = await import('../src/store.js');
  const originalInvoke = core.invoke;
  const pending = deferred();
  let reads = 0;
  core.invoke = (command) => {
    if (command === 'get_status') return ++reads === 1 ? pending.promise : Promise.resolve(freshStatus);
    return originalInvoke(command);
  };
  try {
    const previous = refreshAll();
    const current = refreshAll({ fresh: true });
    await Promise.resolve();
    assert.equal(reads, 1);
    pending.resolve(staleStatus);
    await Promise.all([previous, current]);
    assert.equal(reads, 2);
    assert.equal(store.view.quarantined.length, 0);
  } finally {
    core.invoke = originalInvoke;
  }
});
Object.defineProperty(globalThis, 'navigator', {
  configurable: true,
  value: { userAgent: 'node' },
});

test('does not let an older poll overwrite a completed quarantine recovery', async () => {
  const { store, refreshAll, pollStatus } = await import('../src/store.js');

  await refreshAll();
  const poll = pollStatus();
  const refresh = refreshAll();

  freshRefresh.resolve(freshStatus);
  await refresh;
  assert.equal(store.view.quarantined.length, 0);

  stalePoll.resolve(staleStatus);
  await poll;

  assert.equal(store.view.quarantined.length, 0);
});

const frontendIncident = {
  recovered: false,
  safe_mode: false,
  cause: 'frontend',
  message: '工作台页面抛出了一个未处理的前端异常…工作台本身仍在运行。',
  suspects: [],
  attempts: [],
  log_tail: '',
  log_path: '/tmp/kernel.log',
  hint: '请打开日志并把自检证据里的消息一并反馈。',
  at: 1_789_133_158,
  health: {
    kind: 'unhandled-rejection',
    message: 'TypeError: Assistant stream raw chunk must be a lossless JSON object',
    stack: 'validateRecord@http://127.0.0.1:4090/plugins/:148814:26',
    page_url: 'http://127.0.0.1:4090/',
  },
};

test('切换更新通道等待旧检查，再查新通道并忽略旧状态', async () => {
  const { store, checkShellUpdate, setUpdateChannel, pollStatus, currentUpdateChannel } = await import('../src/store.js');
  const originalInvoke = core.invoke;
  const oldCheck = deferred();
  const oldPoll = deferred();
  const writes = deferred();
  const checks = [];
  let channel = 'test';
  core.invoke = async (cmd, args) => {
    if (cmd === 'get_status') return oldPoll.promise;
    if (cmd === 'set_update_channel') {
      channel = args.channel;
      writes.resolve();
      return channel;
    }
    if (cmd === 'check_shell_update') {
      checks.push(channel);
      if (channel === 'test') return oldCheck.promise;
      return { channel, current: '0.8.3', available: '0.8.4' };
    }
    throw new Error(`unexpected command: ${cmd}`);
  };
  try {
    store.view = statusView({ settings: { update_channel: 'test' } });
    const poll = pollStatus();
    const manual = checkShellUpdate();
    await Promise.resolve();
    const saved = setUpdateChannel('stable');
    await writes.promise;
    assert.deepEqual(checks, ['test']);
    oldCheck.resolve({ channel: 'test', current: '0.8.3', available: '0.9.0-rc.1' });
    await Promise.all([manual, saved]);
    assert.deepEqual(checks, ['test', 'stable']);
    assert.equal(store.shellUpdateVersion, '0.8.4');
    oldPoll.resolve(statusView({ settings: { update_channel: 'test' } }));
    await poll;
    assert.equal(currentUpdateChannel(), 'stable');
  } finally {
    core.invoke = originalInvoke;
    store.shellUpdateVersion = '';
    store.shellUpdateText = '';
  }
});

test('frontend bundle incidents are recorded without opening the modal', async () => {
  const { store, showIncident, isNonFatalFrontendIncident } = await import('../src/store.js');

  store.incidentVisible = false;
  store.incident = null;
  store.lastIncident = null;

  assert.equal(isNonFatalFrontendIncident(frontendIncident), true);
  showIncident(frontendIncident);
  assert.equal(store.incidentVisible, false, '页面仍在运行的前端异常不得弹模态框');
  assert.equal(store.incident, null);
  // store 是 reactive：读回来的是代理，按字段比较。
  assert.equal(store.lastIncident.cause, 'frontend');
  assert.equal(store.lastIncident.message, frontendIncident.message, '但必须记进概览横幅');
  // 概览横幅的「查看详情」显式要求时仍然打开面板，证据不会丢失。
  showIncident(store.lastIncident, { force: true });
  assert.equal(store.incidentVisible, true);
  assert.equal(store.incident.health.kind, 'unhandled-rejection');
});

test('incidents with an actionable suspect or a blank page still interrupt', async () => {
  const { store, showIncident } = await import('../src/store.js');

  store.incidentVisible = false;
  showIncident({
    ...frontendIncident,
    cause: 'plugin',
    message: '工作台页面异常，错误证据指向插件「x」',
    suspects: [{ kind: 'plugin', id: 'x', name: 'x', evidence: 'boom' }],
  });
  assert.equal(store.incidentVisible, true, '有可处置对象的事故照旧弹面板');

  store.incidentVisible = false;
  showIncident({
    ...frontendIncident,
    health: { ...frontendIncident.health, kind: 'blank' },
  });
  assert.equal(store.incidentVisible, true, '白屏报告不受降级影响');

  // 内核启动顺序未就绪：归因明确、第一动作具体（刷新工作台），所以照旧弹面板，
  // 不适用「前端 bundle 异常」那套只上横幅的降级。
  store.incidentVisible = false;
  showIncident({ ...frontendIncident, cause: 'kernel-boot' });
  assert.equal(store.incidentVisible, true);
});

test('the page self-heals a slot assembly failure, so it only banners', async () => {
  // 降级由 kind 决定而不是 cause：这一类的归因是 kernel-boot（证据指向内核），
  // 但页面会在 3 秒后自己重载回来，没有需要用户立刻处理的事——弹模态框只会
  // 被随后的刷新吃掉一半。
  const { store, showIncident, isNonFatalFrontendIncident } = await import('../src/store.js');
  const healed = { ...frontendIncident, cause: 'kernel-boot' };
  healed.health = { ...frontendIncident.health, kind: 'slot-assembly' };

  assert.equal(isNonFatalFrontendIncident(healed), true);
  store.incidentVisible = false;
  showIncident(healed);
  assert.equal(store.incidentVisible, false, '会自愈的一律只上横幅');

  // 额度用掉之后页面改报 runtime-error，那时必须弹——刷新救不回来，用户要动作。
  const spent = { ...frontendIncident, cause: 'kernel-boot' };
  spent.health = { ...frontendIncident.health, kind: 'runtime-error' };
  assert.equal(isNonFatalFrontendIncident(spent), false);
  store.incidentVisible = false;
  showIncident(spent);
  assert.equal(store.incidentVisible, true);
});

test('an unattributable bundle load failure degrades to the banner like its symptom', async () => {
  // 多成员组合路由上的 bundle 加载失败仍然拿不到包名（壳按设计拒绝按成员逐个
  // 匹配），所以它和它引发的启动顺序错误一样没有可处置对象，同样只上横幅。
  const { store, showIncident, isNonFatalFrontendIncident } = await import('../src/store.js');
  const bundleIncident = {
    ...frontendIncident,
    health: {
      kind: 'bundle-load-failure',
      message: '内核客户端模块 bundle 加载失败：http://127.0.0.1:3090/plugins/??a/client.js,b/client.js&rev=1',
      stack: 'http://127.0.0.1:3090/plugins/??a/client.js,b/client.js&rev=1',
      page_url: 'http://127.0.0.1:3090/',
    },
  };

  assert.equal(isNonFatalFrontendIncident(bundleIncident), true);
  store.incidentVisible = false;
  store.lastIncident = null;
  showIncident(bundleIncident);
  assert.equal(store.incidentVisible, false);
  assert.equal(store.lastIncident.health.kind, 'bundle-load-failure', '但失败地址要留在证据里');

  // 反过来：能被归因的 bundle 失败是有处置入口的，照旧弹面板。
  store.incidentVisible = false;
  showIncident({ ...bundleIncident, cause: 'kernel' });
  assert.equal(store.incidentVisible, true);
});
