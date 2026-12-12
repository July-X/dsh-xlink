import test from 'node:test';
import assert from 'node:assert/strict';
import { nextTick } from 'vue';
import { vSlideSelection } from '../src/shell/slideSelection.js';

test('选中底色从当前可见位置移动并适应新宽度，减少动态效果时不播放', async (t) => {
  const original = globalThis.window;
  t.after(() => { if (original === undefined) delete globalThis.window; else globalThis.window = original; });
  let reduce = false;
  globalThis.window = { matchMedia: () => ({ matches: reduce }) };
  const starts = [];
  let rect = { left: 12, top: 24, width: 90 };
  const ink = { getBoundingClientRect: () => rect, animate: frames => starts.push(frames[0].transform) };
  const root = { querySelector: () => ink };
  vSlideSelection.beforeUpdate(root, { oldValue: 'dsh', value: 'mcode' });
  rect = { left: 104, top: 30, width: 120 };
  await nextTick();
  assert.deepEqual(starts, ['translate(-92px, -6px) scaleX(0.75)']);
  reduce = true;
  vSlideSelection.beforeUpdate(root, { oldValue: 'mcode', value: 'dsh' });
  await nextTick();
  assert.equal(starts.length, 1);
});
