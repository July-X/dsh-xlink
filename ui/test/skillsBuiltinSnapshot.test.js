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
import { reactive, ref } from 'vue';
// 可控且**响应式**的 loading 状态：与真实模块一样用 reactive Map 登记 key，
// 测试把它翻成 true 再断言模板真的把 disabled/loading 接到了控件上。
export const globalBusy = ref(false);
export const loading = reactive(new Map());
export function isLoading(key) {
  return loading.get(key) === true;
}
export function setLoading(key, on) {
  if (on) loading.set(key, true);
  else loading.delete(key);
}
export function withLoading(key, fn) {
  if (loading.get(key)) return Promise.resolve(undefined);
  loading.set(key, true);
  (globalThis.__loadingKeys ??= []).push(key);
  return Promise.resolve().then(fn).finally(() => loading.delete(key));
}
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
  assert.match(globalThis.__confirmCalls[0].text, /保留当前的启用状态/);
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
  assert.ok(
    globalThis.__loadingKeys.includes('builtinRollback:' + row.id),
    '共用统一 loading key',
  );
  confirmed.unmount();
});

test('globalBusy 与 loading 真正驱动回退按钮的 disabled / loading 状态', async (t) => {
  const Action = await rollbackAction(t);
  const { globalBusy, setLoading } = await import('../src/shell/loading.js');
  const row = { id: 'pkg', name: 'pstack', installed_version: 'feedbee', builtin_commit: '6b545a7', builtin_version: '0.15.51 (6b545a7)' };
  const buttonOf = (root) => walk(root).find((node) => node.props?.onClick);
  globalThis.__loadingKeys = [];
  globalThis.__confirmCalls = [];

  const busy = mount(Action, { row });
  globalBusy.value = true;
  await settle();
  assert.equal(buttonOf(busy.root).props.disabled, true, 'globalBusy 时按钮必须禁用');
  globalBusy.value = false;
  await settle();
  assert.equal(buttonOf(busy.root).props.disabled, false, '解除 busy 后恢复可点');
  busy.unmount();

  const loading = mount(Action, { row });
  setLoading('builtinRollback:' + row.id, true);
  await settle();
  assert.equal(buttonOf(loading.root).props.loading, true, '同一 loading key 必须显示 spinner');
  setLoading('builtinRollback:' + row.id, false);
  await settle();
  assert.equal(buttonOf(loading.root).props.loading, false);
  loading.unmount();
});

// --- 版本列 / 启用范围列的排版防回归（2026-12-13 所有者暗色截图）-----------
//
// 症状：版本列只有 100px，`内置 0.15.51 (6b545a7)` 用 14px + nowrap 渲染约
// 175px，直接向右穿到「启用范围」列，压在 MiniMax 标签上。修法有三段，缺一段
// 都会复发：chip 自己要能截断、版本列要放得下、五列最小总宽要落在折叠断点内。
// 这一组断言只读源码（不跑浏览器），实机几何由 dispatch 的截图 + rect 数据覆盖。

const themeCss = () => readFileSync('ui/src/theme.css', 'utf8');
const skillsPanelSource = () => readFileSync('ui/src/skills/SkillsPanel.vue', 'utf8');

function ruleBody(css, selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const match = new RegExp(`${escaped}\\s*\\{([^}]*)\\}`).exec(css);
  assert.ok(match, `找不到 ${selector} 的规则`);
  return match[1];
}

test('内置版本 chip 自己就能截断：inline-block + ellipsis + 12px 徽标档', () => {
  const chip = ruleBody(themeCss(), '.builtin-chip');
  // inline-block 才能让 Chromium/WebView2 对直接文本节点做省略号裁切；
  // inline-flex 会把文字包进匿名块，`text-overflow` 静默失效。
  assert.match(chip, /display:\s*inline-block;/, '必须是 inline-block，否则省略号不生效');
  assert.match(chip, /max-width:\s*100%;/, 'chip 不得超出所在格');
  assert.match(chip, /overflow:\s*hidden;/);
  assert.match(chip, /text-overflow:\s*ellipsis;/);
  assert.match(chip, /font-size:\s*var\(--fs-3\);/, '12px 徽标档，与 14px 的主版本号分层');
  assert.doesNotMatch(chip, /display:\s*inline-flex;/, 'inline-flex 下省略号不生效');
});

test('版本列放得下两行内容，五列最小总宽收在折叠断点内', () => {
  const panel = skillsPanelSource();
  const grid = ruleBody(panel, '.skills-row');
  const columnsText = /grid-template-columns:\s*([^;]+);/.exec(grid);
  assert.ok(columnsText, '版本列表格必须有 grid-template-columns');

  // `minmax(150px, 1fr) 72px 160px 220px 120px` → [150, 72, 160, 220, 120]。
  const tracks = [...columnsText[1].matchAll(/minmax\(\s*([\d.]+)px[^)]*\)|([\d.]+)px/g)];
  assert.equal(tracks.length, 5, '必须是五列');
  const mins = tracks.map(([, minmaxPx, fixedPx]) => Number(minmaxPx ?? fixedPx));

  // 第 3 列 = 版本列。`内置 0.15.51 (6b545a7)` 12px + padding 约 140px，
  // 加上 14px 主版本号，160px 才够两行都不截断。
  assert.ok(mins[2] >= 150, `版本列宽度 ${mins[2]}px 小于 150px，chip 会溢出`);
  assert.ok(mins[1] <= 72, `来源列 ${mins[1]}px 过宽，白占版本列的空间`);

  const gap = Number(/gap:\s*(\d+)px;/.exec(grid)?.[1]);
  assert.ok(Number.isFinite(gap), '五列必须有显式 gap');
  const total = mins.reduce((sum, px) => sum + px, 0) + gap * (mins.length - 1);
  assert.equal(total, 770, `五列最小总宽应按 150+72+160+220+120+4×12 算出 770，实际 ${total}`);

  // 折叠断点必须 ≥ 最小总宽，否则 720–770px 区间里五列被压到溢出。
  const breakpoints = [...panel.matchAll(/@container\s*\(max-width:\s*(\d+)px\)/g)].map((m) => Number(m[1]));
  assert.ok(breakpoints.length > 0, '技能表必须有 @container 折叠断点');
  const narrowest = Math.min(...breakpoints);
  assert.ok(narrowest >= total, `折叠断点 ${narrowest}px 小于五列最小总宽 ${total}px`);
});

test('版本格竖排：主版本行与内置 chip 分两行，不横着挤一列', () => {
  const panel = skillsPanelSource();
  const versionCell = panel.slice(
    panel.indexOf('<div class="skills-row__version"'),
    panel.indexOf('<div class="skills-row__targets"'),
  );
  assert.match(versionCell, /<div class="skills-version-main">/, '主版本号包一层 flex 行');
  assert.match(versionCell, /class="meta-version"/);
  assert.ok(
    versionCell.indexOf('</div>') < versionCell.indexOf('<BuiltinVersionChip'),
    'chip 必须排在 `.skills-version-main` 之外（下一行）',
  );

  const versionCss = ruleBody(panel, '.skills-row__version');
  assert.match(versionCss, /flex-direction:\s*column;/, '版本格必须竖排');
  assert.match(versionCss, /align-items:\s*flex-start;/);
  const mainCss = ruleBody(panel, '.skills-version-main');
  assert.match(mainCss, /flex-wrap:\s*wrap;/);
  assert.match(mainCss, /max-width:\s*100%;/);
  // 窄态靠右：折叠后版本格在第二列，右对齐才与操作列同一条边。
  assert.match(panel, /\.skills-row__version\s*\{\s*grid-column:\s*2;\s*grid-row:\s*2;\s*align-items:\s*flex-end;/);
});

test('包级总开关：摘要与 DeepSeek / MiniMax 分成两行，不再挤成一段', () => {
  const panel = skillsPanelSource();
  const start = panel.indexOf('v-if="row.package_toggle"');
  assert.ok(start >= 0);
  const end = panel.indexOf('v-else', start);
  const branch = panel.slice(start, end);

  assert.match(branch, /class="skill-package-toggle"/, '外层必须是独立容器');
  assert.match(
    branch,
    /<div class="skill-package-summary">[\s\S]*全部 \{\{ row\.skills\.length \}\} 项技能[\s\S]*<\/div>\s*<div class="skill-targets">/,
    '摘要标签必须独占一行，两枚总开关才排到第二行',
  );

  const toggleCss = ruleBody(panel, '.skill-package-toggle');
  assert.match(toggleCss, /flex-direction:\s*column;/);
  const summaryCss = ruleBody(panel, '.skill-package-summary');
  assert.match(summaryCss, /flex-wrap:\s*wrap;/);
  assert.match(summaryCss, /align-items:\s*center;/);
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
  const { loading } = await import('../src/shell/loading.js');
  assert.equal(loading.has('builtinRollback:pkg'), false, '失败后必须释放 loading key');
  mounted.unmount();
  globalThis.__rollbackMode = 'ok';
});
