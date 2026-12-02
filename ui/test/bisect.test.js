import assert from 'node:assert/strict';
import test from 'node:test';

// 二分定位的纯展示函数：结局映射、轮数估算、每一步的标题与配色。
// 判定与分治逻辑都在 Rust 侧（bisect.rs），前端只呈现。
const core = {
  invoke() {
    return Promise.reject(new Error('not used in these tests'));
  },
  Channel: class {
    onmessage = null;
  },
};

globalThis.window = { __TAURI__: { core }, navigator: { userAgent: 'node' } };
globalThis.document = {
  hidden: false,
  createElement: () => ({}),
  body: { classList: { toggle() {} } },
  addEventListener() {},
};
Object.defineProperty(globalThis, 'navigator', {
  configurable: true,
  value: { userAgent: 'node' },
});

const {
  conclusionView,
  roundsLeft,
  bisectHeadline,
  stepTitle,
  stepClassName,
} = await import('../src/diagnostics/bisect.js');

test('三种结局各有各的说法，没有「找到根因」这种取值', () => {
  const minimal = conclusionView({ kind: 'minimal-bad-set', members: ['dsh-x'] });
  assert.equal(minimal.label, '已定位到可疑插件范围');
  assert.deepEqual(minimal.members, ['dsh-x']);

  const notInSet = conclusionView({ kind: 'not-in-set', members: [] });
  assert.equal(notInSet.label, '问题不在插件中');

  const aborted = conclusionView({ kind: 'aborted' });
  assert.equal(aborted.label, '排查已停止');
});

test('未知 kind 不能被吞成"排查中"', () => {
  // 否则一次已结束的排查会看起来还在跑，用户会一直等下去。
  const unknown = conclusionView({ kind: 'future-kind-v2' });
  assert.notEqual(unknown.label, '排查中');
  assert.match(unknown.label, /future-kind-v2/);
});

test('没有结论时才算"排查中"', () => {
  assert.equal(conclusionView(null).label, '排查中');
  assert.equal(conclusionView(undefined).label, '排查中');
});

test('轮数估算等于 ceil(log2(n))，与后端同判据', () => {
  assert.equal(roundsLeft(1), 0);
  assert.equal(roundsLeft(2), 1);
  assert.equal(roundsLeft(3), 2);
  assert.equal(roundsLeft(4), 2);
  assert.equal(roundsLeft(8), 3);
  assert.equal(roundsLeft(12), 4);
  assert.equal(roundsLeft(0), 0);
});

test('进行中时把"还要几轮"和"每轮要起一次内核"都说出来', () => {
  // 用户最怕的是以为卡死。耗时预期与剩余轮数缺一不可。
  const text = bisectHeadline({ running: true, remaining: 12, candidateCount: 16 });
  assert.match(text, /剩余 12 个插件待测/);
  assert.match(text, /4 轮/);
  assert.match(text, /隔离环境测试/);
  assert.match(text, /请稍候/);
});

test('进行中但只剩一个候选时不再承诺轮数', () => {
  const text = bisectHeadline({ running: true, remaining: 1, candidateCount: 16 });
  assert.match(text, /0 轮/);
});

test('还没开始 / 已中断说不同的话', () => {
  const none = bisectHeadline({ running: false, conclusion: null, candidateCount: 0 });
  assert.match(none, /暂无排查记录/);

  const partial = bisectHeadline({ running: false, conclusion: null, candidateCount: 8 });
  assert.match(partial, /已停止/);
  assert.match(partial, /继续/, '中断后要说明重新发起能续上');
});

test('每一轮的标题说清试了什么、结果如何', () => {
  assert.equal(
    stepTitle({ round: 1, tried: ['a', 'b'], outcome: 'fail' }),
    '第 1 轮：启用 a、b → 无法启动'
  );
  assert.equal(
    stepTitle({ round: 2, tried: ['c'], outcome: 'pass' }),
    '第 2 轮：启用 c → 启动正常'
  );
  // 没试成不能渲染成"正常"——那会把二分往错方向带。
  assert.match(stepTitle({ round: 3, tried: ['d'], outcome: 'inconclusive' }), /未能完成启动测试/);
});

test('配色按结果分三类', () => {
  assert.equal(stepClassName({ outcome: 'fail' }), 'step-fail');
  assert.equal(stepClassName({ outcome: 'pass' }), 'step-pass');
  assert.equal(stepClassName({ outcome: 'inconclusive' }), 'step-unknown');
});

test('三种终局都必须说得出话——曾经三种 headline 全是空串', () => {
  // 回归钉子：`bisectHeadline` 读的是 `conclusionView().text`，而
  // `conclusionView` 只返回 `{label,type,members}`，于是三种终局在面板上
  // 什么都不显示。上面那条"未知 kind"用例防不住——它防的是没被渲染的值。
  for (const kind of ['minimal-bad-set', 'not-in-set', 'aborted']) {
    const view = { running: false, candidateCount: 8, conclusion: { kind, members: [] } };
    const text = bisectHeadline(view);
    assert.ok(text && text.length > 0, `${kind} 的结论句不能是空的`);
  }
});

test('后端写好的结论文案优先于前端兜底', () => {
  // Rust 侧的 text 带着"这不等于根因"的免责声明，不能被前端另写一句覆盖。
  const text = bisectHeadline({
    running: false,
    candidateCount: 8,
    conclusion: {
      kind: 'minimal-bad-set',
      members: ['dsh-x'],
      text: '能解释现象的最小集合是 { dsh-x }。这不等于根因。',
    },
  });
  assert.match(text, /不等于根因/);
  assert.match(text, /dsh-x/);
});
