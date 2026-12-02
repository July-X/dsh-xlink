// ACP 设置页检测与会话事件折叠：旧连接代次丢弃、同 ID 覆盖、关闭置为本地缓存。
//
// 这三条失效时不报错：症状分别是「旧连接的状态盖回新会话」「同一条回复渲染两遍」
// 与「关掉的会话还能发送」。桥接必须在导入 store 之前就位（bridge.js 顶层读 window）。
import assert from 'node:assert/strict';
import test from 'node:test';

globalThis.window = {
  __TAURI__: {
    core: { invoke: async () => null, Channel: class {} },
    event: { listen: async () => () => {} },
  },
  navigator: { userAgent: "node" },
  addEventListener() {},
  removeEventListener() {},
};
Object.defineProperty(globalThis, "navigator", {
  value: { userAgent: "node" },
  configurable: true,
});

const { acpStore, applyAcpEvent, loadAcpStatus, refreshAcpSettings, setEnabled } = await import('../src/acp/acp.js');

test('冷启动只读取状态，进入设置才为已确认的路径补做握手', async (t) => {
  let status = { enabled: true, state: 'unchecked', cliPath: '/installed/agy', cliVersion: '1.5.21' };
  const calls = [];
  t.mock.method(window.__TAURI__.core, 'invoke', async (command, args) => {
    calls.push(command);
    if (command === 'acp_check') {
      assert.equal(args.confirmedPath, null);
      status = { ...status, state: 'ready' };
    }
    return status;
  });
  await loadAcpStatus();
  assert.deepEqual(calls, ['acp_status']);
  calls.length = 0;
  await Promise.all([loadAcpStatus(), refreshAcpSettings()]);
  assert.deepEqual(calls, ['acp_status', 'acp_check']);
  assert.equal(acpStore.status.state, 'ready');
  calls.length = 0;
  await refreshAcpSettings();
  assert.deepEqual(calls, ['acp_status']);
});

test('关闭时不检测，首次启用只查找候选，再次进入设置仍等待用户确认', async (t) => {
  let status = { enabled: false, state: 'disabled' };
  const checks = [];
  t.mock.method(window.__TAURI__.core, 'invoke', async (command, args) => {
    if (command === 'acp_set_enabled') status = { enabled: args.enabled, state: args.enabled ? 'missing' : 'disabled' };
    if (command === 'acp_check') {
      checks.push(args.confirmedPath);
      status = { enabled: true, state: 'detected', candidatePath: '/installed/agy', cliPath: null };
    }
    return status;
  });
  await refreshAcpSettings();
  assert.deepEqual(checks, []);
  await setEnabled(true);
  await refreshAcpSettings();
  assert.equal(acpStore.status.state, 'detected');
  assert.equal(acpStore.status.cliPath, null);
  await setEnabled(false);
  assert.deepEqual(checks, [null]);
});

function view(generation, overrides = {}) {
  return {
    id: "s1",
    title: "会话",
    project: "/tmp/demo",
    status: "idle",
    generation,
    transcript: [],
    configOptions: [],
    stopReason: null,
    error: null,
    readOnly: false,
    live: true,
    resumable: true,
    permission: null,
    ...overrides,
  };
}

test('旧代次的整份视图与条目都不会写回当前会话', () => {
  acpStore.view = view(3);
  acpStore.sessions = [{ id: "s1", title: "会话", project: "/tmp/demo", status: "idle", cached: false }];
  applyAcpEvent({
    sessionId: "s1",
    generation: 2,
    kind: "session",
    session: view(2, { status: "interrupted" }),
  });
  assert.equal(acpStore.view.status, "idle");
  applyAcpEvent({
    sessionId: "s1",
    generation: 2,
    kind: "entry",
    entry: { id: "e1", role: "agent", text: "迟到", tool: null, at: 1 },
  });
  assert.deepEqual(acpStore.view.transcript, []);
});

test('同一条目 ID 覆盖而不追加，重复通知不会渲染两遍', () => {
  acpStore.view = view(4);
  applyAcpEvent({
    sessionId: "s1",
    generation: 4,
    kind: "entry",
    entry: { id: "e1", role: "agent", text: "第一段", tool: null, at: 1 },
  });
  applyAcpEvent({
    sessionId: "s1",
    generation: 4,
    kind: "entry",
    entry: { id: "e1", role: "agent", text: "第一段第二段", tool: null, at: 1 },
  });
  assert.equal(acpStore.view.transcript.length, 1);
  assert.equal(acpStore.view.transcript[0].text, "第一段第二段");
});

test('关闭事件把当前会话置为只读缓存并同步列表', () => {
  acpStore.view = view(5, { status: "prompting" });
  acpStore.sessions = [{ id: "s1", title: "会话", project: "/tmp/demo", status: "prompting", cached: false }];
  applyAcpEvent({ sessionId: "s1", kind: "closed" });
  assert.equal(acpStore.view.status, "cached");
  assert.equal(acpStore.view.readOnly, true);
  assert.equal(acpStore.view.live, false);
  assert.equal(acpStore.sessions[0].status, "cached");
  assert.equal(acpStore.sessions[0].cached, true);
});

test('其它会话的事件不抢当前视图', () => {
  acpStore.view = view(6);
  applyAcpEvent({
    sessionId: "s2",
    generation: 1,
    kind: "entry",
    entry: { id: "other", role: "agent", text: "别人的", tool: null, at: 1 },
  });
  assert.equal(acpStore.view.id, "s1");
  assert.deepEqual(acpStore.view.transcript, []);
});
