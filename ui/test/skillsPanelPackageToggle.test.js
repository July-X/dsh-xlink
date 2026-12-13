// 包级总开关的挂载测试：把真实 SkillsPanel 编译成 ESM，点一次开关，验证
// 「取消确认不调后端、确认后才调」。源码断言只能证明函数里写了 if (!ok)，
// 证明不了模板把 change 事件真的接到了那个函数上。
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { createRenderer, h } from 'vue';
import { compileScript, parse } from 'vue/compiler-sfc';

const SKILLS_STUB = [
  "import { reactive } from 'vue';",
  "export const setCalls = [];",
  "export const skillStore = reactive({ spec: '', view: {",
  "  rows: [{",
  "    id: 'github.com__July-X__pstack-mirror',",
  "    name: 'pstack-mirror',",
  "    origin: 'git',",
  "    actual_mode: 'link',",
  "    installed_version: '6b545a7',",
  "    latest_version: '',",
  "    pinned: false,",
  "    package_toggle: true,",
  "    description: '',",
  "    skills: [",
  "      { name: 'demo-00', enabled: true, mcode_enabled: false, present: true },",
  "      { name: 'demo-01', enabled: true, mcode_enabled: false, present: true },",
  "    ],",
  "  }],",
  "  shadowed: [], conflicts: [], store_root: '/store', skills_root: '/active',",
  "} });",
  "export function originLabel(value) { return value; }",
  "export function installSkill() {}",
  "export function updateSkill() {}",
  "export function uninstallSkill() {}",
  "export function setSkillEnabled() {}",
  "export function setSkillMcodeEnabled() {}",
  "export function setPackageSkillEnabled(id, name, count, enabled) { setCalls.push({ id, name, count, enabled }); return Promise.resolve(); }",
  "export function setPackageSkillMcodeEnabled() { return Promise.resolve(); }",
  "export function moveAsideShadowedSkills() {}",
  "export function moveAsideConflictingSkills() {}",
  "export function checkSkillUpdates() {}",
].join('\n');

const LOADING_STUB = [
  "import { reactive, ref } from 'vue';",
  "export const globalBusy = ref(false);",
  "export const loading = reactive(new Map());",
  "export function isLoading(key) { return loading.get(key) === true; }",
  "export function setLoading(key, on) { if (on) loading.set(key, true); else loading.delete(key); }",
  "export function withLoading(key, fn) {",
  "  if (loading.get(key)) return Promise.resolve(undefined);",
  "  loading.set(key, true);",
  "  return Promise.resolve().then(fn).finally(() => loading.delete(key));",
  "}",
].join('\n');

const NOTIFY_STUB = [
  "export async function confirmDialog(title, text, ok) {",
  "  globalThis.__confirmCalls.push({ title, text, ok });",
  "  return globalThis.__confirmAnswer;",
  "}",
  "export function openExternalLink() {}",
].join('\n');

const STUBS = {
  'kernel/experience.js': "import { ref } from 'vue';\nexport const mcodeExperience = ref(true);\n",
  'kernel/mcode.js':
    "import { reactive } from 'vue';\nexport const mcode = reactive({ view: { instance_id: 'inst', skills_state: 'ready' } });\nexport function refreshMcodeStatus() {}\n",
  'skills.js': SKILLS_STUB,
  'shell/notify.js': NOTIFY_STUB,
  'shell/loading.js': LOADING_STUB,
  'shell/labels.js': "export function tildePath(value) { return value || ''; }\n",
  'shell/progress.js': "export function withProgress(options, build) { return Promise.resolve(true); }\n",
};

const ICONS = [
  'Refresh', 'InfoFilled', 'Download', 'TopRight', 'Delete', 'Link', 'DocumentCopy',
  'Box', 'RefreshLeft', 'Odometer', 'TrendCharts', 'Connection', 'MagicStick',
  'Collection', 'Tickets', 'SetUp',
];
const ICONS_STUB = 'const Icon = () => null;\n' + ICONS.map((name) => 'export const ' + name + ' = Icon;').join('\n') + '\n';
const LUCIDE_STUB = 'export const MessagesSquare = () => null;\nexport const Send = () => null;\n';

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
      if (url.includes('@element-plus/icons-vue')) {
        return { format: 'module', shortCircuit: true, source: ICONS_STUB };
      }
      if (url.includes('@lucide/vue')) {
        return { format: 'module', shortCircuit: true, source: LUCIDE_STUB };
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
  for (const tag of [
    'el-alert', 'el-button', 'el-empty', 'el-icon', 'el-input',
    'el-popconfirm', 'el-switch', 'el-tag', 'el-tooltip',
  ]) {
    const control = (attrs, { slots }) => h(tag, attrs, slots.default?.());
    control.inheritAttrs = false;
    app.component(tag, control);
  }
  app.mount(root);
  return { root, unmount: () => app.unmount() };
}

const walk = (node) => [node, ...node.children.flatMap(walk)];
const settle = () => new Promise((done) => setImmediate(done));

test('取消停用确认不调后端，确认后只调一次', async (t) => {
  hookModules(t);
  const Panel = (await import('../src/skills/SkillsPanel.vue')).default;
  const { setCalls } = await import('../src/skills/skills.js');
  setCalls.length = 0;
  globalThis.__confirmCalls = [];
  globalThis.__confirmAnswer = false;

  const mounted = mount(Panel, {});
  const deepseek = walk(mounted.root).find((node) =>
    String(node.props?.['aria-label'] ?? '').startsWith('停用 pstack-mirror 全部技能')
  );
  assert.ok(deepseek, '包级 DeepSeek 开关必须渲染');
  await deepseek.props.onChange(false);
  await settle();
  assert.equal(globalThis.__confirmCalls.length, 1, '关闭前必须弹确认框');
  assert.equal(setCalls.length, 0, '取消确认后不能调用 setPackageSkillEnabled');

  globalThis.__confirmAnswer = true;
  await deepseek.props.onChange(false);
  await settle();
  await settle();
  assert.deepEqual(setCalls, [
    { id: 'github.com__July-X__pstack-mirror', name: 'pstack-mirror', count: 2, enabled: false },
  ]);
  mounted.unmount();
});
