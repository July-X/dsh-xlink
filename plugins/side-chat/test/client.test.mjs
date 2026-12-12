import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import test from 'node:test';
import { MAX_SEND_BYTES } from '../host/registry.js';

const CLIENT_URL = new URL('../client/client.js', import.meta.url);
const SOURCE = readFileSync(CLIENT_URL, 'utf8');

test('同一侧聊收到确认失败后，原地解除发送门控并继续发草稿', async () => {
  const { mod, mockReact } = loadClientModule();
  const model = { provider: 'xlink-antigravity-native', model: 'gemini' };
  const draft = '继续发送这条草稿';
  const threadId = '00000000-0000-4000-8000-000000000001';
  const sideSessionId = 'session-xlink-side-' + threadId;
  let renderTab;
  const effects = [];
  const hooks = [];
  const calls = [];
  let index = 0;
  let blocked;
  mockReact.useState = (initial) => {
    const key = index++;
    if (!(key in hooks)) hooks[key] = typeof initial === 'function' ? initial() : initial;
    return [hooks[key], (next) => { hooks[key] = typeof next === 'function' ? next(hooks[key]) : next; }];
  };
  mockReact.useEffect = (effect) => effects.push(effect);
  mod.apply({
    slots: {
      inject(_name, register) { register(); },
      register(meta, component) { if (meta.name === 'sidebar.right.pane.tab') renderTab = component; },
    },
    sidebarRightTabs: { register() {} }, inputTriggers: { registerSource() {} }, shortcuts: { register() {} },
    effect: (register) => register(),
    get(key) {
      if (key === 'conversation') return { blocks: { storeFor(id) {
        assert.equal(id, sideSessionId);
        return { subscribe: () => () => {}, getSnapshot: () => blocked };
      } } };
      return undefined;
    },
  }, { rpc: {
    async remote(method) {
      if (method === 'models/catalog') return { groups: [
        { id: model.provider, name: 'Gemini', models: [{ id: model.model, name: 'Gemini' }] },
      ] };
      if (method === 'session/state') return { running: false, cursor: 0 };
      if (method === 'session/events') return { records: [] };
      assert.fail(method);
    },
    async sideChat(method, payload) {
      if (method === 'getForParent') return { parentState: { draft, selectedModel: model } };
      if (method !== 'send') return {};
      calls.push(payload);
      if (calls.length === 1) {
        blocked = { reason: '请先完成 Antigravity 连接检查' };
        throw Object.assign(new Error('需确认'), { code: 'confirmation_required', details: { sideSessionId } });
      }
      return { sideSessionId, keepDraft: true };
    },
  } });
  const find = (value, predicate) => Array.isArray(value)
    ? value.map((child) => find(child, predicate)).find(Boolean)
    : value && typeof value === 'object' && (predicate(value) ? value : find(value.children, predicate));
  const render = () => {
    index = 0;
    return renderTab({ sessionId: 'parent', useTabInfo: () => ({ tab: { contentId: 'sidebar://xlink-side-chat/' + threadId } }) });
  };
  const send = () => find(render(), (node) => node.props?.className === 'xsc-send').props;
  render();
  for (const effect of effects) effect();
  mockReact.useEffect = () => {};
  await new Promise(setImmediate);
  assert.equal(send().disabled, false);
  send().onClick();
  await new Promise(setImmediate);
  assert.equal(send().disabled, true);
  assert.equal(find(render(), (node) => node.type === 'textarea').props.value, draft);
  blocked = undefined;
  assert.equal(send().disabled, false);
  send().onClick();
  await new Promise(setImmediate);
  assert.equal(calls.length, 2);
  assert.equal(calls[1].sideSessionId, sideSessionId);
  assert.equal(calls[1].content[0].text, draft);
  assert.equal(calls[1].requestId, calls[0].requestId, '取消前未入队，可沿用请求 ID');
  assert.equal(
    find(render(), (node) => node.type === 'textarea').props.value,
    '',
    '发送受理后输入框必须立刻清空，不在 Gemini 回合期间保留草稿',
  );
});

function stripComments(code) {
  return code
    .replace(/\/\*[\s\S]*?\*\//gu, '')
    .replace(/\/\/[^\n]*/gu, '');
}

function loadClientModule() {
  let loaded = null;
  const mockReact = {
    createElement: (type, props, ...children) => ({ type, props, children }),
    createContext: () => ({ Provider: 'context-provider' }),
    useContext: () => null,
    useState: (init) => [typeof init === 'function' ? init() : init, () => {}],
    useEffect: () => {},
    useCallback: (fn) => fn,
    useMemo: (fn) => fn(),
    useSyncExternalStore: (_subscribe, getSnapshot) => getSnapshot(),
    useRef: (init) => ({ current: init }),
  };
  const sandbox = {
    CSS: { escape: (value) => value },
    TextEncoder,
    URL,
    globalThis: null,
    window: {
      __ModuleLoader__: {
        load(entry) {
          loaded = entry;
        },
      },
    },
  };
  sandbox.globalThis = sandbox;
  // 连续求值两次：模拟 client-hmr 热重载，确认无顶层 const/let/class 冲突。
  runInNewContext(SOURCE, sandbox);
  runInNewContext(SOURCE, sandbox);
  assert.ok(loaded && loaded.id === 'xlink-side-chat', '必须向 __ModuleLoader__ 注册 xlink-side-chat');
  const mod = loaded.factory((id) => {
    if (id === 'react') return mockReact;
    if (id === '@deepseek-ai/dsh-client-ui-primitives/client') return {
      Button: 'native-button',
      Menu: 'native-menu',
      MarkdownText: 'native-markdown', UserMessageBubble: 'native-user-bubble', UserTextRun: 'native-text-run',
      useClipboardCopy: () => ({ copied: false, onCopy() {} }),
    };
    throw new Error(`unexpected require(${id})`);
  });
  return { mod, mockReact };
}

test('client.js 遵守客户端单文件方言、绝不调用 Remote session/selectModel，且包含键位与设置入口防护', () => {
  const code = stripComments(SOURCE);
  assert.doesNotMatch(code, /^\s*import\s/mu, '不得有顶层 ESM import');
  assert.doesNotMatch(code, /^(const|let|class)\s/mu, '不得在 factory 外声明顶层 const/let/class');
  assert.doesNotMatch(code, /session\/selectModel/u, '客户端绝不得调用 Remote session/selectModel');
  assert.match(code, /!ev\.ctrlKey\s*&&\s*!ev\.metaKey\s*&&\s*!ev\.altKey/u, 'Ctrl/Meta/Alt+Enter 不得触发发送');
  assert.match(code, /前往模型设置/u, '无可用模型时必须提供前往模型设置按钮');
  assert.match(code, /entriesOfSlot\?\.\(['"]sidebar\.settings['"]\)/u, '应通过真实 slots API 查找设置面板');
  assert.match(code, /openSection\(['"]models['"]\)/u, '应支持直达 models 设置分区');
  assert.match(code, /hydrateForParent\(true\)/u, 'already-formal 时必须强制水合解除 promoting 卡死');
  assert.match(code, /保存侧聊草稿失败/u, 'persistParentState 不得静默吞掉保存错误');
});

test('apply(ctx) 注册原生消息、选区、侧聊命令和快捷键', async () => {
  const { mod, mockReact } = loadClientModule();
  assert.deepEqual(JSON.parse(JSON.stringify(mod.inject)), [
    'slots',
    'sidebarRight',
    'sidebarRightTabs',
    'sessions',
    'workspaces',
    'inputTriggers',
    'shortcuts',
    'uiConversation',
    'locale',
    'remote',
  ]);

  const slotRegistrations = [];
  const rightTabs = [];
  const effects = [];
  const drafts = [];
  const openedTabs = [];
  let source;
  let shortcut;
  let quoteRule;
  const nativePermission = {
    component: 'native-permission',
    locale: 'permission.access',
    inject(sessionId) {
      assert.equal(sessionId, 'side-session');
      return { select() {}, hooks: { permissionCatalog: {} } };
    },
  };

  let permissionEntry = nativePermission;
  const ctx = {
    slots: {
      inject(name, factory) {
        return factory();
      },
      register(meta, component) {
        slotRegistrations.push({ meta, component });
        return () => {};
      },
      entriesOfSlot: (slot) => slot === 'conversation.input.permission' ? [permissionEntry] : [],
    },
    sidebarRight: {
      mounted: { getSnapshot: () => 'parent' },
      openTab(kind) {
        const suffix = String(openedTabs.length + 1).padStart(12, '0');
        openedTabs.push({ kind, id: suffix, contentId: `sidebar://${kind}/00000000-0000-4000-8000-${suffix}` });
      },
      hide() {},
      active() { return openedTabs.at(-1); },
      tabsIn() { return openedTabs; },
      focus() {},
    },
    sidebarRightTabs: {
      register(def) {
        rightTabs.push(def);
        return () => {};
      },
    },
    sessions: { list: { getSnapshot: () => ({ byId: {} }) } },
    locale: { bind: () => () => '' },
    workspaces: { list: { getSnapshot: () => ({ items: [] }) } },
    inputTriggers: { registerSource(value) { source = value; } },
    shortcuts: { register(value) { shortcut = value; } },
    uiConversation: { userText: { register(rule) { quoteRule = rule; } } },
    effect(fn) {
      const cleanup = fn();
      effects.push(cleanup);
      return cleanup;
    },
    get() { return undefined; },
  };

  mod.apply(ctx, { rpc: {
    async remote() {},
    async sideChat(method, payload) {
      if (method === 'saveDraft') drafts.push(payload);
      if (method === 'listForParent') return { threads: [] };
    },
  } });

  assert.equal(rightTabs.length, 1);
  assert.equal(rightTabs[0].id, 'xlink-side-chat');
  assert.equal(rightTabs[0].kind, 'xlink-side-chat');
  assert.equal(rightTabs[0].multiple, true);
  assert.equal(rightTabs[0].canOpen('dsh-resource://xlink-side-chat/legacy'), true);
  assert.equal(rightTabs[0].keepMounted, true);

  const slotNames = slotRegistrations.map((r) => `${r.meta.name}:${r.meta.key ?? r.meta.id}`).sort();
  assert.deepEqual(slotNames, [
    'conversation.chat.text-interaction:quote',
    'conversation.input.dock:xlink-side-chat-composer',
    'conversation.session.header.utilities:xlink-side-chat-open',
    'conversation.user.text.node:xlink-side-chat-quotes',
    'sidebar.right.pane.tab.title:xlink-side-chat',
    'sidebar.right.pane.tab:xlink-side-chat',
    'xlink.side-chat.transcript:undefined',
  ]);
  const composerDock = slotRegistrations.find(({ meta }) => meta.id === 'xlink-side-chat-composer');
  mockReact.useContext = () => (renderPermission) => renderPermission(true);
  const nativeProjection = () => undefined;
  const control = composerDock.component({ sessionId: 'side-session', useProjection: nativeProjection });
  const rendered = control.type(control.props);
  assert.equal(rendered.type, nativePermission.component);
  assert.equal(rendered.props.locked, true);
  assert.equal(rendered.props.useProjection, nativeProjection);
  permissionEntry = { options: { id: 'xlink-antigravity-native' }, component: 'gemini-permission' };
  const sideUseSession = () => {};
  const geminiControl = composerDock.component({ sessionId: 'side-session', useProjection: nativeProjection, useSession: sideUseSession });
  const gemini = geminiControl.type(geminiControl.props);
  assert.equal(gemini.type, 'gemini-permission');
  assert.equal(gemini.props.sessionId, 'side-session');
  assert.equal(gemini.props.useSession, sideUseSession);
  mockReact.useContext = () => null;
  const rawQuotes = '[引用材料 1]\r\n第一段\r\n[/引用材料]\r\n接着引用\r\n[/引用材料]\r\n\r\n' +
    '[引用材料 2]\r\n第二段\r\n[/引用材料]\r\n\r\n我的问题';
  const quoteNode = quoteRule.match(rawQuotes, 0);
  assert.equal(quoteNode.id, 'xlink-side-chat-quotes');
  assert.deepEqual(Array.from(quoteNode.data.quotes), ['第一段\r\n[/引用材料]\r\n接着引用', '第二段']);
  assert.equal(rawQuotes.slice(quoteNode.end), '我的问题');
  assert.equal(quoteRule.match('普通消息\n' + rawQuotes, 0), undefined);
  assert.equal(quoteRule.match('[引用材料 1]\n缺少结束标签', 0), undefined);
  const sentQuotes = slotRegistrations.find((r) => r.meta.name === 'conversation.user.text.node');
  const raw = rawQuotes.slice(0, quoteNode.end);
  assert.equal(sentQuotes.component({ node: quoteNode, raw, interactive: true }).props.text, raw);
  mockReact.useContext = () => true;
  assert.equal(sentQuotes.component({ node: quoteNode, raw, interactive: true }).props.quotes, quoteNode.data.quotes);
  const tab = slotRegistrations.find((r) => r.meta.name === 'sidebar.right.pane.tab');
  assert.equal(tab.meta.children['xlink.side-chat.transcript'].scope, 'session');
  const transcript = slotRegistrations.find((r) => r.meta.name === 'xlink.side-chat.transcript');
  let factory;
  transcript.component({
    t: () => '在新对话中分支',
    renderFactorySlot(name, props, options) { factory = { name, props, options }; },
  });
  assert.equal(factory.name, 'conversation.content');
  assert.equal(factory.props.variant, 'embedded');
  factory.options.slots.views({
    renderSlot(name, props) {
      assert.equal(name, 'conversation.session');
      assert.equal(props.view, 'chat');
    },
  });

  const parent = { sessionId: 'parent' };
  assert.equal((await source.candidates(parent, { query: 'si', position: 'leading' }))[0].name, 'side');
  assert.equal(await source.matchEnter(parent, '/sideways', undefined, { attachments: 0 }), undefined);
  await assert.rejects(source.matchEnter(parent, '/side 问题', undefined, { attachments: 1 }), /移除附件/u);
  const bare = await source.matchEnter(parent, '/side', undefined, { attachments: 0 });
  assert.equal((await bare.claim.submit('')).kind, 'success');
  const argued = await source.matchEnter(parent, '/side 新问题', undefined, { attachments: 0 });
  assert.equal((await argued.claim.submit('新问题')).kind, 'success');
  assert.equal(openedTabs.length, 2);
  assert.equal(drafts[0].draft, '新问题');
  assert.match(drafts[0].threadId, /000000000002$/u);
  assert.equal((await bare.claim.submit('')).kind, 'success');
  assert.equal(openedTabs.length, 2);
  assert.equal(shortcut.resolve().status, 'handled');
  shortcut.resolve().run();
  assert.equal(openedTabs.length, 2);
  const selection = slotRegistrations.find((r) => r.meta.name === 'conversation.chat.text-interaction');
  assert.ok(selection.meta.priority < 0);
  const nativeQuotes = [];
  const action = (text, label) => selection.component({
    ...parent,
    readText: () => text,
    inputActions: { insertQuote(value) { nativeQuotes.push(value); return true; } },
  }).children.find((button) => button?.children[0] === label).props.onClick();
  action('主会话引用', '引用文本');
  assert.deepEqual(nativeQuotes, ['主会话引用']);
  assert.equal(openedTabs.length, 2);
  action('第一段引用', '在新侧聊中提问');
  assert.equal(openedTabs.length, 3);
  assert.match(drafts.at(-1).threadId, /000000000003$/u);
  action('追加引用', '引用到当前侧聊');
  assert.equal(openedTabs.length, 3);
  assert.deepEqual(Array.from(drafts.at(-1).quotes, (quote) => quote.text), ['第一段引用', '追加引用']);
  assert.equal(drafts.at(-1).dropParentContext, true);

  const header = slotRegistrations.find((r) => r.meta.name === 'conversation.session.header.utilities');
  header.component(parent).props.onClick();
  await new Promise(setImmediate);
  assert.equal(openedTabs.length, 4);
});

test('模型菜单可设置侧聊思考强度，首问携带选项，已建侧聊可恢复提供方默认', async () => {
  const { mod, mockReact } = loadClientModule();
  const state = [];
  const refs = [];
  const mountEffects = [];
  let nextHook = 0;
  let nextRef = 0;
  mockReact.useRef = (initial) => {
    const index = nextRef++;
    return refs[index] ??= { current: initial };
  };
  mockReact.useState = (initial) => {
    const index = nextHook++;
    if (!(index in state)) state[index] = typeof initial === 'function' ? initial() : initial;
    return [state[index], (update) => {
      state[index] = typeof update === 'function' ? update(state[index]) : update;
    }];
  };
  mockReact.useEffect = (effect) => { mountEffects.push(effect); };

  const route = { provider: 'thinking', model: 'same-model' };
  const catalog = { groups: [
    { id: route.provider, name: '可思考', models: [{ id: route.model, name: '同名模型', reasoning: {
      defaultEffort: 'high', efforts: [{ id: 'high', name: '高' }, { id: 'max', name: '最高' }],
    } }] },
    { id: 'plain', name: '普通', models: [{ id: route.model, name: '同名模型' }] },
  ] };
  const calls = [];
  let renderTab;
  let modelsUpdated;
  let setup;
  let catalogReply = () => catalog;
  mod.apply({
    effect(fn) { return fn(); },
    slots: {
      inject(_slot, fn) { return fn(); },
      register(meta, component) { if (meta.name === 'sidebar.right.pane.tab') renderTab = component; },
    },
    sidebarRightTabs: { register() {} },
    inputTriggers: { registerSource() {} },
    shortcuts: { register() {} },
    remote: { $on(event, listener) {
      assert.equal(event, 'llm/models-updated');
      modelsUpdated = listener;
      return () => {};
    } },
  }, { rpc: {
    async remote(method) {
      if (method === 'models/catalog') return catalogReply();
      if (method === 'session/state') return { cursor: 0, running: false };
      if (method === 'session/events') return { records: [] };
      assert.fail(method);
    },
    async sideChat(method, payload) {
      calls.push({ method, payload });
      if (method === 'getForParent') return { parentState: { draft: '侧聊问题', selectedModel: route } };
      if (method === 'send') return { sideSessionId: 'side' };
      return {};
    },
  } });

  const render = (legacy = false) => {
    nextHook = 0;
    nextRef = 0;
    return renderTab({
      sessionId: 'parent',
      useTabInfo: () => ({ tab: { contentId: legacy
        ? 'dsh-resource://xlink-side-chat/legacy' : 'sidebar://xlink-side-chat/00000000-0000-4000-8000-000000000001' } }),
      renderSlot(name, props) {
        if (name === 'xlink.side-chat.gemini-setup') setup = props;
        return null;
      },
    });
  };
  const find = (node, predicate) => {
    if (Array.isArray(node)) return node.map((child) => find(child, predicate)).find(Boolean);
    if (!node || typeof node !== 'object') return undefined;
    return predicate(node) ? node : find(node.children, predicate);
  };
  const menu = () => find(render(), (node) => node.type === 'native-menu').props;
  const trigger = () => menu().anchor.props;
  const waitForRpc = () => new Promise(setImmediate);
  render();
  for (const effect of mountEffects.splice(0)) effect();
  mockReact.useEffect = () => {};
  await waitForRpc();

  assert.match(trigger().title, /高/u);
  catalogReply = () => ({ groups: [] });
  modelsUpdated();
  await waitForRpc();
  assert.equal(trigger().disabled, false);
  assert.equal(setup.needed, true);
  assert.equal(setup.locked, false);
  setup = undefined;
  assert.ok(find(render(true), (node) => node.children?.includes('可在工作台加载 Gemini 模型，或在新建侧聊中加载。')));
  assert.equal(setup, undefined);
  const older = Promise.withResolvers();
  let menuRefreshes = 0;
  catalogReply = () => { menuRefreshes++; return older.promise; };
  trigger().onClick();
  assert.equal(menuRefreshes, 1);
  catalog.groups.push({ id: 'xlink-antigravity-native', name: 'Gemini', models: [{ id: 'gemini', name: 'Gemini Test' }] });
  catalogReply = () => catalog;
  modelsUpdated();
  await waitForRpc();
  older.resolve({ groups: [] });
  await waitForRpc();
  render();
  assert.equal(setup.needed, false);
  catalogReply = () => Promise.reject(new Error('background catalog failure'));
  modelsUpdated();
  await waitForRpc();
  assert.equal(find(render(), (node) => node.children?.includes('读取模型目录失败：background catalog failure')), undefined);
  assert.equal(setup.needed, false);
  catalogReply = () => catalog;
  trigger().onClick();
  trigger().onClick();
  menu().onSelect('effort');
  assert.equal(menu().selectedId, 'default');
  menu().onSelect('effort:max');
  await waitForRpc();
  assert.equal(calls.find(({ method }) => method === 'saveDraft').payload.selectedModel.reasoningEffort, 'max');
  assert.match(trigger().title, /最高/u);

  find(render(), (node) => node.type === 'button' && node.props?.['aria-label'] === '发送').props.onClick();
  await waitForRpc();
  assert.equal(calls.find(({ method }) => method === 'send').payload.model.reasoningEffort, 'max');

  trigger().onClick();
  menu().onSelect('effort');
  assert.equal(menu().selectedId, 'effort:max');
  menu().onSelect('default');
  await waitForRpc();
  assert.equal(calls.at(-1).method, 'selectModel');
  assert.equal(calls.at(-1).payload.sessionId, 'side');
  assert.equal(Object.hasOwn(calls.at(-1).payload, 'reasoningEffort'), false);

  trigger().onClick();
  menu().onSelect('model');
  assert.equal(menu().selectedId, '["thinking","same-model"]');
  assert.equal(menu().items.filter((item) => item.label === '同名模型').length, 2);
  assert.ok(menu().items.some((item) => item.label === 'Gemini Test'));
  menu().search.onChange('普通');
  assert.equal(menu().items.filter((item) => item.label === '同名模型').length, 1);
  menu().onSelect('["plain","same-model"]');
  await waitForRpc();
  assert.equal(calls.at(-1).payload.provider, 'plain');
  trigger().onClick();
  assert.equal(menu().items.some(({ id }) => id === 'effort'), false);
});

test('引用字节上限校验（单段 8 KiB / 合计 24 KiB）、标题提取与事件解析正确', () => {
  const { mod } = loadClientModule();
  const h = mod._test;

  assert.equal(h.validateQuoteAddition([], '   ').ok, false);
  const singleOver = 'a'.repeat(h.MAX_QUOTE_BYTES + 1);
  assert.equal(h.validateQuoteAddition([], singleOver).ok, false);

  const chunk = 'b'.repeat(8 * 1024);
  const quotes = [{ text: chunk }, { text: chunk }, { text: chunk }];
  assert.equal(h.validateQuoteAddition(quotes, 'x').ok, false, '合计超 24 KiB 必须拒绝');
  assert.equal(h.validateQuoteAddition([{ text: 'hello' }], 'world').ok, true);

  assert.equal(h.MAX_DRAFT_BYTES, 32 * 1024);
  assert.equal(h.MAX_QUOTE_COUNT, 50);
  assert.equal(h.MAX_PROMPT_BYTES, MAX_SEND_BYTES, 'client 与 host 的发送总上限必须一致');
  const maxPrompt = h.composePromptText(quotes, 'd'.repeat(32 * 1024));
  assert.ok(h.utf8Bytes(maxPrompt) <= h.MAX_PROMPT_BYTES, '满额引用+满额草稿不得因包装标签被总上限误拒');
  const fiftyQuotes = Array.from({ length: 50 }, () => ({ text: 'x' }));
  assert.equal(h.validateQuoteAddition(fiftyQuotes, 'x').ok, false, '超过 50 条引用必须拒绝');
  assert.equal(h.validateQuoteAddition(fiftyQuotes.slice(0, 49), 'x').ok, true);
  assert.equal(h.isKnownPromoteFailure('side-chat/session-running'), true);
  assert.equal(h.isKnownPromoteFailure('side-chat/formal-missing'), false);
  assert.equal(h.isKnownPromoteFailure('network-error'), false);

  assert.equal(h.extractTitle('\n  第一行   标题 \n第二行'), '第一行 标题');
  assert.equal(h.extractPromoteTitle('[引用材料 1]\n这段引用有几行\n[/引用材料]\n\n请分析这里的问题\n第二行'), '请分析这里的问题');
  assert.equal(h.extractPromoteTitle('[引用材料 1]\n只有引用第一行\n[/引用材料]'), '只有引用第一行');
  assert.match(h.composePromptText([{ text: '摘录' }], '问题'), /\[引用材料 1\]\n摘录\n\[\/引用材料\]\n\n问题/u);

  const parsed = h.parseEventsToMessages([
    { type: 'event', event: { type: 'request/header', seq: 0, data: { header: { config: { provider: 'fake-b', model: 'same-model' } } } } },
    { type: 'event', event: { type: 'user/message', seq: 1, data: { id: 'u1', source: { kind: 'user', rpcId: 'r1' }, content: [{ type: 'text', text: '问' }] } } },
    { type: 'event', event: { type: 'user/message', seq: 2, data: { id: 'inj-1', source: { kind: 'agent-instructions' }, content: [{ type: 'text', text: '隐藏AGENTS' }] } } },
    { type: 'event', event: { type: 'user/message', seq: 3, data: { id: 'inj-2', source: { kind: 'model-selection' }, content: [{ type: 'text', text: '模型切换通知' }] } } },
    { type: 'event', event: { type: 'user/message', seq: 4, data: { id: 'inj-3', content: [{ type: 'text', text: '缺少source的注入' }] } } },
    { type: 'event', event: { type: 'user/message', seq: 5, surfaceOp: 'replace', data: { id: 'inj-4', source: { kind: 'user' }, content: [{ type: 'text', text: '替换消息' }] } } },
    { type: 'event', event: { type: 'assistant/message', seq: 6, surfaceOp: 'replace', data: { id: 'a-rep', content: [{ type: 'text', text: '被替换旧答' }] } } },
    { type: 'event', event: { type: 'assistant/message', seq: 7, data: { id: 'a1', content: [{ type: 'text', text: '答' }] } } },
  ]);
  assert.equal(parsed.messages.length, 2);
  assert.equal(parsed.messages[0].text, '问');
  assert.equal(parsed.messages[1].text, '答');
  assert.deepEqual(JSON.parse(JSON.stringify(parsed.messages[1].model)), { provider: 'fake-b', model: 'same-model' });
});

test('真实加载器的 RPC 配置不是测试传输，回退到同源 fetch', async () => {
  const { mod } = loadClientModule();
  const { resolveRpcClient } = mod._test;
  const calls = [];
  const rpc = resolveRpcClient({
    rpc: { timeoutMs: 5_000 },
    fetch: async (url, request) => {
      const wire = JSON.parse(request.body);
      calls.push({ url, wire });
      return { ok: true, json: async () => ({ type: 'server-response', rpcId: wire.rpcId, result: { ok: true, value: 'ok' } }) };
    },
  });
  assert.equal(await rpc.remote('models/catalog', {}), 'ok');
  assert.equal(await rpc.sideChat('getForParent', { parentSessionId: 'parent' }), 'ok');
  assert.equal(calls[0].url, '/api/models/catalog');
  assert.equal(calls[0].wire.method, 'models/catalog');
  assert.equal(calls[1].url, '/api/xlink-side-chat');
  assert.equal(calls[1].wire.payload.parentSessionId, 'parent');

  const explicit = { remote() {}, sideChat() {} };
  assert.equal(resolveRpcClient({ rpc: explicit }), explicit);
  assert.equal(typeof resolveRpcClient({ rpc: { remote() {} }, fetch: { method: 'POST' } }).sideChat, 'function');
});

test('只有新版模型目录路由不存在时才回退到旧内核', async () => {
  const { resolveRpcClient } = loadClientModule().mod._test;
  const methods = [];
  let status = 404;
  const rpc = resolveRpcClient({ fetch: async (url, request) => {
    const { method, rpcId } = JSON.parse(request.body);
    assert.equal(url, `/api/${method}`);
    methods.push(method);
    if (method === 'models/catalog') return { ok: false, status };
    return { ok: true, json: async () => ({ type: 'server-response', rpcId, result: { ok: true, value: 'legacy' } }) };
  } });
  assert.equal(await rpc.remote('models/catalog', {}), 'legacy');
  status = 403;
  await assert.rejects(rpc.remote('models/catalog', {}), /HTTP 403/);
  assert.deepEqual(methods, ['models/catalog', 'session/modelCatalog', 'models/catalog']);
});

test('会话状态和事件读同一序号，排队不能提前停轮询，空闲页能读出真实回复载荷', async () => {
  const { mod } = loadClientModule();
  let state = { cursor: 9, running: false, queue: [{ rpcId: 'pending' }] };
  let stateResolved = false;
  const reply = {
    event: {
      type: 'assistant/message',
      surfaceOp: 'append',
      seq: 11,
      data: {
        turn: 1,
        step: 1,
        message: {
          id: 'a1',
          role: 'assistant',
          content: [{ type: 'text', text: '最终回复' }],
          source: { kind: 'model', provider: 'fake-b', model: 'same-model' },
        },
      },
    },
  };
  const rpc = {
    async remote(method, { request }) {
      if (method === 'session/state') {
        stateResolved = false;
        assert.equal(request.sessionId, 'side');
        await Promise.resolve();
        stateResolved = true;
        return state;
      }
      assert.equal(method, 'session/events');
      assert.equal(stateResolved, true, '不能在状态读取完成前取事件页');
      assert.equal(request.address.sessionId, 'side');
      assert.equal(request.throughSeq, state.cursor, '必须根据状态给出的截点读事件');
      return { records: request.throughSeq >= 11 ? [
        reply, { event: { type: 'model/selection', seq: 12, data: { provider: 'fake-a', model: 'same-model' } } },
      ] : [] };
    },
  };
  const queued = await mod._test.readSideExecution(rpc, 'side');
  assert.equal(queued.running, true);
  assert.equal(queued.messages.length, 0);
  state = { cursor: 12, running: false, queue: [] };
  const settled = await mod._test.readSideExecution(rpc, 'side');
  assert.equal(settled.running, false);
  assert.equal(settled.selectedModel.provider, 'fake-a', '重开时应恢复最后一次显式选模，而不是旧回复的模型');
  assert.deepEqual(JSON.parse(JSON.stringify(settled.messages)), [{
    id: 'a1', role: 'assistant', text: '最终回复', turn: 1, step: 1, model: { provider: 'fake-b', model: 'same-model' },
  }]);
});

test('历史回退保留未闭合的 DSML 和后续正文', () => {
  const { mod } = loadClientModule();
  const text = '第一段\n\n<｜｜DSML｜｜function_calls>\n\n后续正文';
  const reply = mod._test.AssistantReply({ message: { text } });
  const markdown = reply.children.find((child) => child?.type === 'native-markdown');
  assert.equal(markdown.props.text, text);
});

test('原生流式显示期间跳过历史请求，空闲后一次补齐结束事件与下一轮回复', async () => {
  const { mod } = loadClientModule();
  const { readSideExecution } = mod._test;
  let state = { cursor: 3, running: false, queue: [] };
  let reads = 0;
  const events = [
    { seq: 4, type: 'turn/end', data: { reason: { kind: 'error', error: { code: 'TRANSPORT', message: 'terminated' } } } },
    { seq: 8, type: 'assistant/message', data: { message: { id: 'a2', content: [{ type: 'text', text: '第二轮回复' }] } } },
    { seq: 9, type: 'turn/end', data: { reason: { kind: 'completed' } } },
  ];
  const rpc = { async remote(method, { request }) {
    if (method === 'session/state') return state;
    reads += 1;
    return { records: events.filter(({ seq }) => seq <= request.throughSeq) };
  } };
  const before = await readSideExecution(rpc, 'side');
  state = { cursor: 7, running: true, queue: [] };
  const live = await readSideExecution(rpc, 'side', before, true);
  assert.equal(reads, 1);
  assert.equal(live.cursor, 3);
  assert.equal(live.running, true);
  assert.equal(live.messages, before.messages);
  const fallback = await readSideExecution(rpc, 'side', live);
  assert.equal(fallback.messages[0].text, 'terminated');
  state = { cursor: 9, running: false, queue: [] };
  const settled = await readSideExecution(rpc, 'side', live, true);
  assert.equal(reads, 3);
  assert.equal(settled.running, false);
  assert.deepEqual(Array.from(settled.messages, ({ role, text }) => [role, text]), [
    ['notice', 'terminated'], ['assistant', '第二轮回复'],
  ]);
});

test('排队期间保留未落盘的本地消息，空状态响应不抛错且保留 reasoningEffort', async () => {
  const { mod } = loadClientModule();
  const { mergePendingLocalMessages, parseEventsToMessages, readSideExecution } = mod._test;

  const localMsg = { id: 'local-r1', role: 'user', text: '排队中的问题', requestId: 'r1' };
  const admitted = parseEventsToMessages([{ type: 'user/message', seq: 2, data: {
    id: 'u1', source: { kind: 'user', rpcId: 'r1' }, content: [{ type: 'text', text: localMsg.text }],
  } }]).messages[0];
  const older = { id: 'u0', role: 'user', text: '旧问题' };
  const plain = (v) => JSON.parse(JSON.stringify(v));
  assert.deepEqual(plain(mergePendingLocalMessages([localMsg], [], true)), [localMsg]);
  assert.deepEqual(plain(mergePendingLocalMessages([older, localMsg], [admitted], true)), [plain(admitted)]);
  const sameText = { ...admitted, requestId: 'different-request' };
  assert.deepEqual(plain(mergePendingLocalMessages([localMsg], [sameText], true)), [sameText, localMsg]);
  assert.deepEqual(plain(mergePendingLocalMessages([localMsg], [], false)), []);

  const emptyRes = await readSideExecution({ remote: async () => undefined }, 'side');
  assert.equal(emptyRes.running, false);
  assert.deepEqual(plain(emptyRes.messages), []);

  const parsed = parseEventsToMessages([
    { event: { type: 'model/selection', seq: 1, data: { provider: 'fake-a', model: 'm1', reasoningEffort: 'high' } } },
  ]);
  assert.deepEqual(plain(parsed.selectedModel), {
    provider: 'fake-a', model: 'm1', reasoningEffort: 'high',
  });
  const defaulted = parseEventsToMessages([{ type: 'request/header', data: { header: {
    config: { provider: 'fake-a', model: 'm1', reasoningEffort: 'high' },
    adapterDefaults: { reasoningEffort: true },
  } } }]);
  assert.deepEqual(plain(defaulted.selectedModel), { provider: 'fake-a', model: 'm1' });
  assert.equal(defaulted.lastHeaderModel.reasoningEffort, 'high');
});

test('侧聊历史沿同一截点翻页，并从上次截点补齐新增事件', async () => {
  const { mod } = loadClientModule();
  let cursor = 52;
  const requests = [];
  const history = Array.from({ length: 125 }, (_, seq) => ({ event: {
    seq, type: 'user/message', surfaceOp: 'append', data: {
      id: `u-${seq}`, source: { kind: 'user', rpcId: `r-${seq}` }, content: [{ type: 'text', text: `问题 ${seq}` }],
    },
  } }));
  const rpc = { async remote(method, { request }) {
    if (method === 'session/state') return { cursor, running: true };
    requests.push([request.throughSeq, request.beforeSeq]);
    const end = Math.min(request.throughSeq + 1, request.beforeSeq ?? Infinity);
    const start = Math.max(0, end - 50);
    return { records: history.slice(start, end), hasMore: start > 0 };
  } };
  const read = () => mod._test.readSideExecution(rpc, 'side');
  const first = await read();
  assert.deepEqual(requests.splice(0), [[52, undefined], [52, 3]]);
  assert.equal(first.messages.length, 53);
  assert.equal(first.messages[0].text, '问题 0');

  await mod._test.readSideExecution(rpc, 'side', first);
  assert.deepEqual(requests, []);
  cursor = 124;
  const next = await mod._test.readSideExecution(rpc, 'side', first);
  assert.deepEqual(requests.splice(0), [[124, undefined], [124, 75]]);
  assert.deepEqual(Array.from(next.messages, (msg) => msg.id), history.map(({ event }) => event.data.id));
});
