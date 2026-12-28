// 面板测试的共用脚手架：把真实 SFC 编译成 ESM，只替换 DOM、Element Plus 控件和原生 IPC。
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { createRenderer, h } from 'vue';
import { compileScript, parse } from 'vue/compiler-sfc';

export function mountPanel(Panel) {
  const create = (tag, text) => ({
    tag, text, children: [], props: {}, style: {},
    get dataset() { return { lanPeer: this.props['data-lan-peer'] }; },
    closest(selector) { return this.dataset.lanPeer ? this : this.parent?.closest(selector); },
    querySelectorAll() { return walk(this).filter((el) => el.dataset.lanPeer); },
    getBoundingClientRect() { return this.bounds; },
  });
  const remove = (node) => {
    if (!node.parent) return;
    node.parent.children.splice(node.parent.children.indexOf(node), 1);
    node.parent = null;
  };
  const renderer = createRenderer({
    createElement: create, createText: (text) => create(null, text), createComment: () => create(null),
    insert(node, parent, anchor) {
      remove(node);
      parent.children.splice(anchor ? parent.children.indexOf(anchor) : parent.children.length, 0, node);
      node.parent = parent;
    },
    remove, parentNode: (node) => node.parent,
    nextSibling: (node) => node.parent?.children[node.parent.children.indexOf(node) + 1],
    setText: (node, text) => { node.text = text; },
    setElementText: (node, text) => { node.text = text; node.children = []; },
    patchProp: (node, name, _, value) => { node.props[name] = value; },
  });
  const root = create('root');
  const app = renderer.createApp(Panel);
  for (const tag of ['el-icon', 'el-button', 'el-input', 'el-select', 'el-option', 'el-switch', 'el-tooltip']) {
    const control = (attrs, { slots }) => h(tag, attrs, slots.default?.());
    control.inheritAttrs = false;
    app.component(tag, control);
  }
  const dialog = (attrs, { slots }) => attrs['model-value'] ? h('dialog', attrs, slots.default()) : null;
  dialog.inheritAttrs = false;
  app.component('el-dialog', dialog);
  app.mount(root);
  return { root, unmount: () => app.unmount() };
}

export const walk = (node) => [node, ...node.children.flatMap(walk)];
export const text = (node) => walk(node).map((item) => item.text ?? '').join('');
export const settle = () => new Promise((done) => setImmediate(done));

// 在测试进程里注册 SFC 加载器；test:ui 每个文件一个进程，所以每个文件调用一次。
export async function loadPanel(t) {
  const hook = registerHooks({ load(url, context, next) {
    if (!url.endsWith('.vue')) return next(url, context);
    const { descriptor } = parse(readFileSync(new URL(url), 'utf8'), { filename: url });
    return { format: 'module', shortCircuit: true, source: compileScript(descriptor, { id: url, inlineTemplate: true }).content };
  } });
  t.after(() => hook.deregister());
  return (await import('../../src/lan-transfer/LanTransferPanel.vue')).default;
}
