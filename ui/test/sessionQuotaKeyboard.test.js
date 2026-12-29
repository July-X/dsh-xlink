// 挂载真实组件并回送两扇窗口之间的事件。模拟 DOM 焦点，系统焦点另由桌面用例验证。
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire, registerHooks } from 'node:module';
import { createRenderer, markRaw, nextTick } from 'vue';
import { setTimeout as wait } from 'node:timers/promises';

const require = createRequire(import.meta.url);
const { parse, compileScript } = require(require.resolve('@vue/compiler-sfc', { paths: [require.resolve('vue')] }));

test('额度条键盘打开、解冷、切换、Esc 归焦与鼠标悬停互不干扰', async (t) => {
  const actions = [];
  const listeners = new Map();
  const events = new EventTarget();
  globalThis.window = events;
  globalThis.document = Object.assign(new EventTarget(), { activeElement: null, hidden: false });
  let latest;
  let rejectNextShow = null;
  const hideCalls = [];
  const resizeCalls = [];
  const emit = (name, payload) => listeners.get(name)?.({ payload });
  globalThis.quotaTest = {
    actions, emit,
    listen(name, cb) { listeners.set(name, cb); return () => listeners.delete(name); },
    async invoke(cmd, args) {
      if (cmd === 'get_session_quota_popover_state') return latest;
      if (cmd === 'resize_session_quota_popover') {
        resizeCalls.push(args);
        return;
      }
      if (cmd === 'show_session_quota_popover') {
        if (rejectNextShow) {
          const promise = rejectNextShow;
          rejectNextShow = null;
          return promise;
        }
        latest = args.request.state;
        await emit('session-quota-popover-update', latest);
      }
      if (cmd === 'hide_session_quota_popover') {
        hideCalls.push(args ?? {});
        const keyboardId = latest?.keyboardId;
        const openSeq = latest?.openSeq ?? null;
        latest = null;
        emit('session-quota-popover-hidden', { keyboardId, openSeq, restoreFocus: args?.restoreFocus });
      }
    },
  };
  const mounted = [];
  t.after(() => {
    for (const app of mounted) app.unmount();
    delete globalThis.quotaTest;
    delete globalThis.window;
    delete globalThis.document;
  });
  const stub = `
    export const { invoke, listen, emit, actions } = globalThis.quotaTest;
    export const resolvedTheme = { value: 'light' }, store = { activePanel: 'sessions' };
    export const accountsStore = {}, pendingUsageTab = {}, subscription = { refreshingIds: [] };
    export const followAccounts = () => () => {}, openAccountsTab = () => {}, switchChatgptAccount = () => {};
    export const clearAccountCooldown = (...args) => actions.push(['clear', ...args]);
    export const switchKeyAccount = (...args) => actions.push(['switch', ...args]);
    export const isProviderRefreshing = () => false, loadSubscriptionSummary = () => {}, refreshSubscription = () => {};
    export const refreshSubscriptionProvider = () => {}, syncSubscriptionAfterAccountChange = () => {};
    export const subscriptionProviderForSwitchProvider = () => '';
    export const buildSessionQuotaItems = () => [{
      id: 'minimax_cn', label: 'MiniMax', summaryText: '50%', tiers: [], balances: [], kind: 'plan',
      accountContext: { poolProvider: 'minimax_cn', accounts: [
        { id: 'a', name: '主号', active: true }, { id: 'b', name: '备用', coolingDown: true },
      ] },
    }];
  `;
  const hooks = registerHooks({
    load(url, context, next) {
      if (url.endsWith('.vue')) {
        const { descriptor } = parse(readFileSync(new URL(url), 'utf8'), { filename: url });
        return { format: 'module', shortCircuit: true, source: compileScript(descriptor, { id: url, inlineTemplate: true }).content };
      }
      if (/\/ui\/src\/.*\.js$/.test(url)) return { format: 'module', shortCircuit: true, source: stub };
      return next(url, context);
    },
  });
  t.after(() => hooks.deregister());
  const buttons = node => node.tag === 'button' ? (node.props.disabled ? [] : [node]) : node.children.flatMap(buttons);
  const create = (tag, text) => markRaw({
    tag, text, children: [], props: {},
    focus() { document.activeElement = this; },
    getBoundingClientRect() { return { left: 20, top: 5, width: 70, height: 25 }; },
    querySelectorAll() { return buttons(this); },
    querySelector() { return buttons(this)[0]; },
    contains(el) { return buttons(this).includes(el); },
  });
  const renderer = createRenderer({
    createElement: create, createText: text => create(null, text), createComment: () => create(null),
    insert(node, parent, anchor) {
      parent.children.splice(anchor ? parent.children.indexOf(anchor) : parent.children.length, 0, node);
      node.parent = parent;
    },
    remove(node) { node.parent.children.splice(node.parent.children.indexOf(node), 1); },
    parentNode: node => node.parent, nextSibling: node => node.parent?.children[node.parent.children.indexOf(node) + 1],
    setText(node, text) { node.text = text; }, setElementText(node, text) { node.text = text; node.children = []; },
    patchProp(node, key, _, value) { node.props[key] = value; },
  });
  const mount = component => {
    const root = create('root');
    const app = renderer.createApp(component.default);
    app.mount(root);
    mounted.push(app);
    return root;
  };
  const strip = mount(await import('../src/subscription/SessionQuotaStrip.vue'));
  const pop = mount(await import('../src/subscription/SessionQuotaPopover.vue'));
  await nextTick();
  const [chip] = buttons(strip);
  const keyboardClick = button => button.props.onClick({ type: 'click', currentTarget: button, detail: 0 });
  chip.focus();
  assert.ok(!latest, '聚焦不得自动打开');
  assert.equal(typeof chip.props.onClick, 'function', '原生按钮必须处理 Enter 和空格产生的 click');
  keyboardClick(chip);
  await nextTick();
  assert.ok(latest.keyboardId);
  const controls = buttons(pop);
  assert.equal(document.activeElement, controls[0]);
  chip.props.onPointerleave();
  emit('session-quota-popover-hover', { inside: false });
  await wait(220);
  assert.ok(latest, '键盘操作不依赖鼠标位置');
  for (const text of ['解除冷却', '切换']) {
    const button = controls.find(el => el.text === text);
    button.focus();
    keyboardClick(button);
  }
  assert.deepEqual(actions, [['clear', 'minimax_cn', 'b'], ['switch', 'minimax_cn', 'b']]);
  const press = key => events.dispatchEvent(Object.assign(new Event('keydown', { cancelable: true }), { key }));
  controls.at(-1).focus();
  press('Tab');
  assert.equal(document.activeElement, controls[0]);
  press('Escape');
  await nextTick();
  assert.equal(latest, null);
  assert.equal(document.activeElement, chip);
  chip.props.onPointerenter({ currentTarget: chip });
  await wait(140);
  assert.ok(latest && !latest.keyboardId);
  assert.equal(document.activeElement, chip);
  chip.props.onPointerleave();
  emit('session-quota-popover-hover', { inside: true });
  await wait(220);
  assert.ok(latest);
  emit('session-quota-popover-hover', { inside: false });
  await wait(220);
  assert.equal(latest, null);

  let rejectHover;
  rejectNextShow = new Promise((_, reject) => { rejectHover = reject; });
  chip.props.onPointerenter({ currentTarget: chip });
  await wait(140);
  keyboardClick(chip);
  await nextTick();
  assert.ok(latest?.keyboardId);
  rejectHover(new Error('模拟旧悬停请求失败'));
  await wait(20);
  assert.ok(latest?.keyboardId, '旧悬停请求失败不得关闭后打开的键盘浮窗');

  // 1) 缩放请求携带 providerId
  assert.ok(
    resizeCalls.some((call) => call?.providerId === 'minimax_cn'),
    'resize_session_quota_popover 必须携带 providerId'
  );

  // 2) 悬停模式下迟到的旧 openSeq hidden 事件不得清空新打开的浮窗状态
  press('Escape');
  await nextTick();
  chip.props.onPointerenter({ currentTarget: chip });
  await wait(140);
  assert.ok(latest && !latest.keyboardId);
  const currentSeq = latest.openSeq;
  emit('session-quota-popover-hidden', { keyboardId: null, openSeq: currentSeq - 1, restoreFocus: false });
  await nextTick();
  assert.ok(latest && !latest.keyboardId, '旧 openSeq 的 hidden 事件不得清空当前悬停浮窗');
  chip.props.onPointerleave();
  await wait(220);
  assert.equal(latest, null, '正常移出后仍可关闭悬停浮窗');

  // 3) 键盘打开后点击「管理账号」只发送一次 hide 且带 restoreFocus: true，不聚焦已离开页面的按钮
  hideCalls.length = 0;
  keyboardClick(chip);
  await nextTick();
  const buttonText = (el) => el.text ?? el.children.map((c) => c.text ?? '').join('');
  const openAccountsBtn = buttons(pop).find((el) => buttonText(el).includes('管理账号'));
  assert.ok(openAccountsBtn, '浮窗应存在「管理账号」按钮');
  keyboardClick(openAccountsBtn);
  await nextTick();
  assert.equal(hideCalls.length, 1, '跳转动作只应发送一次 hide_session_quota_popover');
  assert.equal(hideCalls[0]?.restoreFocus, true, '键盘打开跳转时应归还主窗焦点');

  // 4) 鼠标点击可固定浮窗且不强抢焦点，再次点击同一芯片切换关闭
  chip.props.onClick({ type: 'click', currentTarget: chip, detail: 1 });
  await nextTick();
  assert.ok(latest?.keyboardId, '鼠标点击应固定浮窗');
  assert.equal(latest.focusFirst, false, '鼠标点击固定不应强抢按钮焦点');
  chip.props.onPointerleave();
  emit('session-quota-popover-hover', { inside: false });
  await wait(220);
  assert.ok(latest?.keyboardId, '鼠标点击固定后离开不应自动关闭');
  const pointerDown = async (target) => {
    const event = new Event('pointerdown');
    Object.defineProperty(event, 'target', { value: target });
    document.dispatchEvent(event);
    await nextTick();
  };
  await pointerDown({ closest: (sel) => (sel === '.session-quota-chip' ? chip : null) });
  assert.ok(latest?.keyboardId, '点击芯片本身不应被外部点击逻辑关闭');
  await pointerDown({ closest: () => null });
  assert.equal(latest, null, '点击芯片以外应关闭已固定浮窗');
  chip.props.onClick({ type: 'click', currentTarget: chip, detail: 1 });
  await nextTick();
  assert.ok(latest?.keyboardId, '关闭后再次点击应重新固定浮窗');
  chip.props.onClick({ type: 'click', currentTarget: chip, detail: 1 });
  await nextTick();
  assert.equal(latest, null, '再次点击同一芯片应关闭已固定的浮窗');
});
