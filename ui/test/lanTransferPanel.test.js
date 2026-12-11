import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import test from 'node:test';
import { createRenderer, h } from 'vue';
import { compileScript, parse } from 'vue/compiler-sfc';

// Mount the actual SFCs; replace only the DOM, Element Plus controls, and native IPC.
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

test('restores local state and never redirects a native drop to a shifted or offline peer', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  const binding = { name: 'test nic', address: '192.168.7.2', netmask: '255.255.255.0', cidr: '192.168.7.0/24' };
  const a = { id: 'full-fingerprint-a', ip: '192.168.7.3', device: 'AA01' };
  const b = { id: 'full-fingerprint-b', ip: '192.168.7.4', device: 'AA02' };
  let snapshot = { supported: true, device: 'LOCAL', interfaces: [binding], selected: binding, network_error: null, network_warning: null,
    receiving: true, pairing_code: null, peers: [a, b], folder: 'C:/isolated/received',
    invitation: { id: 'incoming', device: b.device, files: [{ name: 'fixture.txt', size: 8 }], total: 8, folder: 'C:/isolated/received' },
    transfers: [{ id: 'transfer', direction: 'sent', device: a.device, state: 'running', bytes: 1, total: 8, message: null }],
    history: [{ id: 'history', direction: 'received', device: b.device, files: ['old.txt'], finished_at: 1, partial: true }],
  };
  const calls = [];
  let dropEvent;
  let unlistened = false;
  let hit;
  let delaySnapshot;
  globalThis.window = {
    devicePixelRatio: 2,
    navigator: { userAgent: 'node' },
    __TAURI__: {
      core: { async invoke(cmd, { request }) {
        assert.equal(cmd, 'lan_transfer');
        calls.push(request);
        if (request.action === 'pick_and_send') throw new Error('请检查文件权限');
        if (request.action === 'snapshot' && delaySnapshot) return delaySnapshot;
        if (request.action === 'accept') snapshot = { ...snapshot, invitation: null };
        if (request.action === 'create_code') snapshot = { ...snapshot, pairing_code: request.direct ? 'XL1-synthetic-direct' : '004307' };
        return snapshot;
      } },
      webview: { getCurrentWebview: () => ({ async onDragDropEvent(fn) {
        dropEvent = fn;
        return () => { unlistened = true; };
      } }) },
    },
  };
  globalThis.document = { elementFromPoint(x, y) {
    assert.deepEqual([x, y], [30, 20]);
    return hit;
  } };
  const hook = registerHooks({ load(url, context, next) {
    if (!url.endsWith('.vue')) return next(url, context);
    const { descriptor } = parse(readFileSync(new URL(url), 'utf8'), { filename: url });
    return { format: 'module', shortCircuit: true, source: compileScript(descriptor, { id: url, inlineTemplate: true }).content };
  } });
  t.after(() => hook.deregister());
  const { default: Panel } = await import('../src/lan-transfer/LanTransferPanel.vue');
  const { root, unmount } = mount(Panel);
  t.after(() => { if (!unlistened) unmount(); });
  const find = (predicate) => walk(root).find(predicate);
  const click = (label) => find((node) => ['el-button', 'button'].includes(node.tag) && text(node) === label).props.onClick();
  const dialogWith = (title) => find((node) => node.tag === 'dialog' && node.props.title === title);
  const close = (title) => dialogWith(title).props['onUpdate:modelValue'](false);
  const cards = () => walk(root).filter((node) => node.dataset.lanPeer);
  const emitDrop = (type) => dropEvent({ payload: { type, position: { x: 60, y: 40 }, paths: ['C:/isolated/sample.txt'] } });
  await settle();
  assert.deepEqual(calls, [{ action: 'snapshot' }]);
  for (const value of ['LOCAL', 'fixture.txt', 'C:/isolated/received']) assert.ok(text(root).includes(value));
  // supported 为真时不得再显示「此构建未启用局域网传输」——macOS 放开后这一行
  // 是用户看到的第一个信号，它还在就等于功能没开。
  assert.doesNotMatch(text(root), /未启用局域网传输/);
  assert.match(text(root), /传输中.*12%/);
  assert.doesNotMatch(text(root), /old.txt/);
  find((node) => node.tag === 'button' && text(node).includes('局域网 IP')).props.onClick();
  await settle();
  assert.ok(dialogWith('本机与网络'));
  assert.equal(find((node) => node.tag === 'el-switch').props['model-value'], true);
  close('本机与网络');
  click('配对设备');
  await settle();
  click('生成六位配对码');
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'create_code' });
  const tiles = () => find((node) => node.tag === 'code' && node.props['aria-describedby'] === 'lan-pin-label');
  assert.deepEqual(walk(tiles()).filter((node) => node.tag === 'span').map(text), [...'004307']);
  const code = () => find((node) => node.props.id === 'lan-peer-code');
  for (const invalid of ['12345', '12345a', '1234567']) {
    code().props['onUpdate:modelValue'](invalid);
    await settle();
    assert.equal(find((node) => node.props['native-type'] === 'submit').props.disabled, true);
  }
  code().props['onUpdate:modelValue'](' 004307 ');
  await settle();
  find((node) => node.tag === 'form').props.onSubmit({ preventDefault() {} });
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'add_peer', code: '004307' });
  assert.equal(code().props.modelValue, '');
  click('使用长码直连');
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'create_code', direct: true });
  assert.equal(tiles(), undefined);
  assert.equal(find((node) => node.props.id === 'lan-pairing-code').props['model-value'], 'XL1-synthetic-direct');
  code().props['onUpdate:modelValue']('XL1-synthetic-direct');
  await settle();
  find((node) => node.tag === 'form').props.onSubmit({ preventDefault() {} });
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'add_peer', code: 'XL1-synthetic-direct' });
  close('配对设备');
  click('保存位置');
  await settle();
  assert.ok(text(dialogWith('默认保存位置')).includes('C:/isolated/received'));
  click('选择目录');
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'pick_folder' });
  close('默认保存位置');
  let resolveStale;
  delaySnapshot = new Promise((resolve) => { resolveStale = resolve; });
  t.mock.timers.tick(1000);
  const stale = snapshot;
  click('接受');
  await settle();
  delaySnapshot = undefined;
  resolveStale(stale);
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'accept', id: 'incoming' });
  assert.doesNotMatch(text(root), /fixture.txt/);
  click('历史记录');
  await settle();
  assert.match(text(dialogWith('本机传输历史')), /old.txt.*部分完成/);
  click('打开所在文件夹');
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'open_folder', id: 'history' });
  close('本机传输历史');

  const search = find((node) => node.props.id === 'lan-peer-search');
  search.props['onUpdate:modelValue']('.7.4');
  await settle();
  assert.deepEqual(cards().map((card) => card.dataset.lanPeer), [b.id]);
  find((node) => node.props['aria-label'] === `向设备 ${b.device} 选文件发送`).props.onClick();
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'pick_and_send', peer: b.id });
  assert.match(text(find((node) => node.props.role === 'alert')), /请检查文件权限/);
  search.props['onUpdate:modelValue']('');
  await settle();
  const [cardA, cardB] = cards();
  cardA.bounds = { left: 0, right: 60, top: 0, bottom: 40 };
  cardB.bounds = { left: 80, right: 140, top: 0, bottom: 40 };
  hit = cardA;
  emitDrop('enter');
  snapshot = { ...snapshot, peers: [b, { ...a, ip: null }] };
  t.mock.timers.tick(1000);
  await settle();
  assert.deepEqual(cards().map((card) => card.dataset.lanPeer), [a.id, b.id]);
  emitDrop('drop');
  await settle();
  assert.match(text(root), /目标设备已离线/);
  assert.ok(!calls.some((call) => call.action === 'send_dropped'));

  snapshot = { ...snapshot, peers: [a, b] };
  t.mock.timers.tick(1000);
  await settle();
  emitDrop('enter');
  hit = cardB;
  emitDrop('drop');
  await settle();
  assert.match(text(root), /直接放到目标设备卡片/);
  assert.ok(!calls.some((call) => call.action === 'send_dropped'));

  hit = cardA;
  emitDrop('enter');
  emitDrop('drop');
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'send_dropped', peer: a.id, paths: ['C:/isolated/sample.txt'] });
  unmount();
  assert.equal(unlistened, true);
  const previousCalls = calls.length;
  emitDrop('drop');
  t.mock.timers.tick(1000);
  assert.equal(calls.length, previousCalls);
});

