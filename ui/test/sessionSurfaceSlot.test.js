import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { createSessionSlotWriter, HIDDEN_SESSION_SLOT, sessionSlotClipPath, sessionSlotRequest } from '../src/shell/sessionSurfaceSlot.js';

test('会话坐标按逻辑像素向内收齐，离开视口时请求隐藏', () => {
  const viewport = { width: 800, height: 600 };
  assert.deepEqual(sessionSlotRequest('official-chat', { left: 174.5, top: 104.25, right: 801, bottom: 599.75 }, viewport), {
    kind: 'official-chat', bounds: { x: 175, y: 105, width: 625, height: 494 },
  });
  assert.equal(sessionSlotRequest('harness', { left: 810, top: 100, right: 920, bottom: 500 }, viewport), HIDDEN_SESSION_SLOT);
});

test('原生坐标 IPC 在途时，切页隐藏覆盖排队的旧坐标', async () => {
  const sent = [];
  let release;
  const setSlot = createSessionSlotWriter((slot) => {
    sent.push(slot);
    if (sent.length === 1) return new Promise((resolve) => { release = resolve; });
  });
  const original = { kind: 'harness', bounds: { x: 200, y: 120, width: 560, height: 420 } };
  const first = setSlot(original);
  await setSlot({ ...original, bounds: { ...original.bounds, x: 180 } });
  await setSlot(HIDDEN_SESSION_SLOT);
  assert.deepEqual(sent, [original]);
  release();
  await first;
  await setSlot(HIDDEN_SESSION_SLOT);
  assert.deepEqual(sent, [original, HIDDEN_SESSION_SLOT]);
});

test('会话动作按钮直接提供悬停提示，不创建覆盖原生会话的 DOM 浮层', () => {
  const source = readFileSync(new URL('../src/shell/SessionSurfacePanel.vue', import.meta.url), 'utf8');
  const template = source.split('<template>')[1].split('<style')[0].replace(/<!--[\s\S]*?-->/g, '');
  const toolbar = template.match(/<header\b[^>]*>([\s\S]*?)<\/header>/)[1];
  assert.doesNotMatch(toolbar, /<el-tooltip\b|head-tip-icon|role="tooltip"/);
  const actions = toolbar.match(/<el-button\b[^>]*@click="toggleSessionPlacement"[^>]*>/g) ?? [];
  assert.equal(actions.length, 1, '弹出与归位应共用一枚工具栏按钮');
  const [action] = actions;
  const title = action.match(/:title="([^"]+)"/)?.[1];
  const label = action.match(/:aria-label="([^"]+)"/)?.[1];
  assert.ok(title, '悬停提示应使用按钮自带的 title');
  assert.equal(title, label, '悬停提示和读屏名称应描述同一个动作');
});

test('只为嵌入工作台裁掉面板的鼠标命中区；隐藏后恢复完整面板', () => {
  const bounds = { x: 90, y: 35, width: 390, height: 265 };
  for (const kind of ['harness', 'mcode-workbench']) {
    assert.equal(sessionSlotClipPath({ kind, bounds }),
      'polygon(evenodd, 0 0, 100% 0, 100% 100%, 0 100%, 0 0, 90px 35px, 90px 300px, 480px 300px, 480px 35px, 90px 35px)');
  }
  assert.equal(sessionSlotClipPath(HIDDEN_SESSION_SLOT), '');
  assert.equal(sessionSlotClipPath({ kind: 'official-chat', bounds }), '');
});
