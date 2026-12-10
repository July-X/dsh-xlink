import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import test from 'node:test';
import { createRenderer, h } from 'vue';
import { compileScript, parse } from 'vue/compiler-sfc';

// 门禁关着时后端回的是 supported=false 的空壳快照（Rust 侧
// lan_transfer::unsupported_snapshot）。面板必须据此显示那句提示，而不是给一个
// 看着能用的界面。
//
// **单独一个文件**：ui/src/shell/bridge.js 在模块加载时就捕获了
// window.__TAURI__.core，同进程里再换一份桥接不生效——桥接是模块级常量。
// 仓库的 test:ui 本来就是每个测试文件一个进程。
function mount(Panel) {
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
  for (const tag of ['el-icon', 'el-button', 'el-input', 'el-select', 'el-option', 'el-switch']) {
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

const walk = (node) => [node, ...node.children.flatMap(walk)];
const text = (node) => walk(node).map((item) => item.text ?? '').join('');
const settle = () => new Promise((done) => setImmediate(done));

test('shows the unsupported notice and no operable UI when the build has the feature off', async (t) => {
  // 假定时器：面板开着 setInterval，用真定时器的话用例失败时进程不会退出。
  t.mock.timers.enable({ apis: ['setInterval'] });
  const calls = [];
  globalThis.window = {
    devicePixelRatio: 2,
    navigator: { userAgent: 'node' },
    __TAURI__: {
      core: { async invoke(cmd, { request }) {
        assert.equal(cmd, 'lan_transfer');
        calls.push(request);
        return { supported: false, device: '', interfaces: [], selected: null, network_error: null,
          network_warning: null, receiving: false, pairing_code: null, peers: [], invitation: null,
          transfers: [], folder: '', history: [] };
      } },
      webview: { getCurrentWebview: () => ({ async onDragDropEvent() { return () => {}; } }) },
    },
  };
  globalThis.document = { elementFromPoint() { return null; } };
  const hook = registerHooks({ load(url, context, next) {
    if (!url.endsWith('.vue')) return next(url, context);
    const { descriptor } = parse(readFileSync(new URL(url), 'utf8'), { filename: url });
    return { format: 'module', shortCircuit: true, source: compileScript(descriptor, { id: url, inlineTemplate: true }).content };
  } });
  t.after(() => hook.deregister());
  const { default: Panel } = await import('../src/lan-transfer/LanTransferPanel.vue');
  const { root, unmount } = mount(Panel);
  t.after(() => unmount());
  await settle();
  assert.deepEqual(calls, [{ action: 'snapshot' }]);
  assert.match(text(root), /此构建未启用局域网传输/);
  // 门禁关着时不该出现任何可操作的界面。
  assert.doesNotMatch(text(root), /选择局域网网卡/);
  assert.doesNotMatch(text(root), /配对设备/);
});
