// 技能页内置快照（pstack）的 UI 契约：版本 chip、回退按钮显隐、确认框、
// 以及回退命令的调用与失败呈现。
//
// 手法与 lanTransferPanel 的脚手架一致：把真实 SFC 编译成 ESM，只替换 DOM、
// Element Plus 控件与三个有副作用的 shell 模块（进度面板 / 确认框 / loading）。
// 判据本身（canRollbackBuiltin）跑的是真实实现，不在这里重写一遍。
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { createRenderer, h } from 'vue';
import { compileScript, parse } from 'vue/compiler-sfc';

const STUBS = {
  'shell/progress.js': `
export const progressCalls = [];
export function withProgress(options, build) {
  progressCalls.push({ options, payload: build('test-channel') });
  return Promise.resolve(globalThis.__rollbackMode === 'fail' ? false : true);
}
`,
  'shell/notify.js': `
export async function confirmDialog(title, text, ok) {
  globalThis.__confirmCalls.push({ title, text, ok });
  return globalThis.__confirmAnswer;
}
`,
  'shell/loading.js': `
import { ref } from 'vue';
export const globalBusy = ref(false);
export function isLoading() { return false; }
export function withLoading(key, fn) { globalThis.__loadingKeys.push(key); return Promise.resolve().then(fn); }
`,
};

function hookModules(t) {
  const hook = registerHooks({
    load(url, context, next) {
      if (url.endsWith('.vue')) {
        const { descriptor } = parse(readFileSync(new URL(url), 'utf8'), { filename: url });
        return {
          format: 'module',
          shortCircuit: true,
          source: compileScript(descriptor, { id: url, inlineTemplate: true }).content,
        };
      }
      for (const [suffix, source] of Object.entries(STUBS)) {
        if (url.replaceAll('\\', '/').endsWith(suffix)) {
          return { format: 'module', shortCircuit: true, source };
        }
      }
      return next(url, context);
    },
  });
  t.after(() => hook.deregister());
}

function mount(component, props) {
  const create = (tag, text) => ({ tag, text, children: [], props: {} });
  const remove = (node) => {
    if (!node.parent) return;
    node.parent.children.splice(node.parent.children.indexOf(node), 1);
    node.parent = null;
  };
  const renderer = createRenderer({
    createElement: create,
    createText: (text) => create(null, text),
    createComment: () => create(null),
    insert(node, parent, anchor) {
      remove(node);
      parent.children.splice(anchor ? parent.children.indexOf(anchor) : parent.children.length, 0, node);
      node.parent = parent;
    },
    remove,
    parentNode: (node) => node.parent,
    nextSibling: (node) => node.parent?.children[node.parent.children.indexOf(node) + 1],
    setText: (node, text) => {
      node.text = text;
    },
    setElementText: (node, text) => {
      node.text = text;
      node.children = [];
    },
    patchProp: (node, name, _, value) => {
      node.props[name] = value;
    },
  });
  const root = create('root');
  const app = renderer.createApp({ render: () => h(component, props) });
  for (const tag of ['el-tooltip', 'el-button', 'el-icon']) {
    const control = (attrs, { slots }) => h(tag, attrs, slots.default?.());
    control.inheritAttrs = false;
    app.component(tag, control);
  }
  app.mount(root);
  return { root, unmount: () => app.unmount() };
}

const walk = (node) => [node, ...node.children.flatMap(walk)];
const text = (node) => walk(node).map((item) => item.text ?? '').join('');
const settle = () => new Promise((done) => setImmediate(done));

async function panelChip(t) {
  hookModules(t);
  return (await import('../src/skills/BuiltinVersionChip.vue')).default;
}

async function rollbackAction(t) {
  hookModules(t);
  return (await import('../src/skills/BuiltinRollbackAction.vue')).default;
}

test('内置版本 chip 只在后端给出内置快照元数据时显示', async (t) => {
  const Chip = await panelChip(t);
  const without = mount(Chip, { row: { id: 'pkg', installed_version: '6b545a7' } });
  assert.equal(text(without.root).trim(), '', '没有内置元数据的包不显示 chip');
  without.unmount();

  const withBuiltin = mount(Chip, {
    row: { id: 'pkg', installed_version: 'feedbee', builtin_version: '0.15.51 (6b545a7)' },
  });
  assert.match(text(withBuiltin.root), /内置 0\.15\.51 \(6b545a7\)/);
  withBuiltin.unmount();
});

test('回退按钮只在 installed_version 与内置 commit 不一致时出现', async (t) => {
  const Action = await rollbackAction(t);
  const same = mount(Action, {
    row: { id: 'pkg', name: 'pstack', installed_version: '6b545a7', builtin_commit: '6b545a7', builtin_version: '0.15.51 (6b545a7)' },
  });
  assert.equal(
    walk(same.root).filter((node) => node.props?.onClick).length,
    0,
    '已是内置版本时不给回退入口',
  );
  same.unmount();

  const different = mount(Action, {
    row: { id: 'pkg', name: 'pstack', installed_version: 'feedbee', builtin_commit: '6b545a7', builtin_version: '0.15.51 (6b545a7)' },
  });
  const buttons = walk(different.root).filter((node) => node.props?.onClick);
  assert.equal(buttons.length, 1, '更新过的包必须给回退按钮');
  assert.match(String(buttons[0].props['aria-label']), /回退 pstack 到内置版本/);
  different.unmount();
});

test('确认后调用 skill_rollback_builtin，取消则什么都不做', async (t) => {
  const Action = await rollbackAction(t);
  const { progressCalls } = await import('../src/shell/progress.js');
  progressCalls.splice(0);
  globalThis.__confirmCalls = [];
  globalThis.__loadingKeys = [];
  const row = { id: 'github.com__July-X__pstack-mirror', name: 'pstack-mirror', installed_version: 'feedbee', builtin_commit: '6b545a7', builtin_version: '0.15.51 (6b545a7)' };

  const cancelled = mount(Action, { row });
  globalThis.__confirmAnswer = false;
  await walk(cancelled.root).find((node) => node.props?.onClick).props.onClick();
  await settle();
  assert.equal(globalThis.__confirmCalls.length, 1, '点击先弹确认框');
  assert.match(globalThis.__confirmCalls[0].text, /保留每个技能的启用状态/);
  assert.match(globalThis.__confirmCalls[0].text, /仍可在这一行点「更新」/);
  assert.equal(progressCalls.length, 0, '取消后不得发命令');
  cancelled.unmount();

  const confirmed = mount(Action, { row });
  globalThis.__confirmAnswer = true;
  await walk(confirmed.root).find((node) => node.props?.onClick).props.onClick();
  await settle();
  assert.equal(progressCalls.length, 1);
  assert.equal(progressCalls[0].options.cmd, 'skill_rollback_builtin');
  assert.equal(progressCalls[0].payload.id, row.id);
  assert.deepEqual(globalThis.__loadingKeys, ['builtinRollback:' + row.id], '共用统一 loading key');
  confirmed.unmount();
});

test('回退失败只收敛为失败提示，不把异常抛回面板', async (t) => {
  const Action = await rollbackAction(t);
  const { progressCalls } = await import('../src/shell/progress.js');
  progressCalls.splice(0);
  globalThis.__confirmCalls = [];
  globalThis.__loadingKeys = [];
  globalThis.__confirmAnswer = true;
  globalThis.__rollbackMode = 'fail';
  const mounted = mount(Action, {
    row: { id: 'pkg', name: 'pstack', installed_version: 'feedbee', builtin_commit: '6b545a7', builtin_version: '0.15.51 (6b545a7)' },
  });
  await walk(mounted.root).find((node) => node.props?.onClick).props.onClick();
  await settle();
  assert.equal(progressCalls.length, 1);
  assert.match(progressCalls[0].options.fail, /回退到内置版本失败/);
  mounted.unmount();
  globalThis.__rollbackMode = 'ok';
});
