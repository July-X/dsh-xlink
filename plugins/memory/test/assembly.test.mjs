// 装配层（`host/index.js`）的**执行**判据——这一份存在的唯一理由，是补上「只把源码当
// 文本扫锚点」留下的那个洞。
//
// 2026-10-18 的真机故障：三个工具（`memory_search` / `memory_read` / `memory_propose`）
// 里读的是 `apply` 的局部变量 `workspaceRegistry`，而 `registerTools` 在**模块作用域**——
// 那是个自由变量，一调用必抛 `ReferenceError: workspaceRegistry is not defined`。真机会话里
// 这个错误累计几百次（一个会话 149 次），三个工具**从来没成功过一次**；而当时的判据全绿，
// 因为它们只把 `host/index.js` 当文本扫锚点（`smoke.test.mjs` 里那几条），从不执行它。
//
// 做法：临时目录 + 两个 peer 包的最小桩 + 一个真的回环 HTTP 桩桥，然后 `import()` 整个
// 装配层并**调用三个工具**。不碰内核、不碰网络、不碰用户的数据目录。
import assert from 'node:assert/strict';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import test from 'node:test';

import { TOKEN_ENV, URL_ENV } from '../host/bridge.js';
import { MAX_INJECTIONS_PER_SESSION, MAX_LIBRARY_REFRESHES_PER_SESSION, MAX_TOTAL_BYTES_PER_SESSION } from '../host/policy.js';

// `ui/src/memory/memory.js` 顶层 import 了 `bridge.js`，后者在模块求值期就读
// `window.__TAURI__`——下面「三处词表同一套」那条判据要 import 面板那份，所以桩必须
// 在这里就位（与 `smoke.test.mjs` 同一套桩）。
globalThis.window = {
  __TAURI__: { core: { invoke: () => Promise.resolve([]), Channel: class { onmessage = null; } } },
  addEventListener() {},
  removeEventListener() {},
};
Object.defineProperty(globalThis, 'navigator', { value: { userAgent: 'node' }, configurable: true });

const here = dirname(fileURLToPath(import.meta.url));

/** 一个 peer 包的最小桩。装配层只用到 `defineTool` 与两个 LLM 构造器。 */
function stubPackage(root, name, source) {
  const dir = join(root, 'node_modules', ...name.split('/'));
  mkdirSync(dir, { recursive: true });
  writeFileSync(
    join(dir, 'package.json'),
    JSON.stringify({ name, version: '0.0.0', type: 'module', main: 'index.js' })
  );
  writeFileSync(join(dir, 'index.js'), source);
}

/**
 * 把 `host/` 连同桩装进一个临时目录并求值，返回装配层的入口与几个探针。
 *
 * 注册表桩会记下每次 `resolveByPath` 的实参——「工具真的用了现取的那份注册表」这条
 * 只能靠它证，靠「没抛异常」证不了（抛在别处也一样没抛 ReferenceError）。
 */
async function loadAssembly({ withManifest = true } = {}) {
  const root = mkdtempSync(join(tmpdir(), 'memory-assembly-'));
  stubPackage(root, '@deepseek-ai/dsh-tools', 'export const defineTool = (spec) => spec;\n');
  stubPackage(
    root,
    '@deepseek-ai/dsh-llm',
    'export class BlockAssembler {}\nexport const createUserMessage = (input) => input;\n'
  );
  cpSync(join(here, '..', 'host'), join(root, 'host'), { recursive: true });
  // package.json 也要在：插件版本从**自身清单**读（P1 账本的 `plugin_version`）。
  // 只拷 host/ 时读不到 → `unknown`；那条降级由下面的「读不到版本」用例钉住。
  if (withManifest) cpSync(join(here, '..', 'package.json'), join(root, 'package.json'));
  const mod = await import(pathToFileURL(join(root, 'host', 'index.js')).href);

  const tools = [];
  const lookups = [];
  const resolved = [];
  const pluginHandlers = new Map();
  const services = new Map();
  const ctx = {
    logger: { warn() {}, info() {}, error() {} },
    on(event, cb) { pluginHandlers.set(event, cb); },
    provide(name, value) { services.set(name, value); },
    inject(names, cb) {
      // 内核的 `ctx.inject` 在服务就绪时把**子上下文**交给回调（pre-step 靠
      // `workspaceRegistry` 解析工作区 id）。桩里也要真的调一次，否则 pre-step 永远拿不到
      // 注册表——「账本带夹紧后的 workspace_id」那条判据就只能测到空串。
      if (typeof cb !== 'function') return;
      const scoped = {};
      for (const name of Array.isArray(names) ? names : [names]) scoped[name] = ctx.get(name);
      cb(scoped);
    },
    get(name) {
      lookups.push(name);
      return name === 'workspaceRegistry'
        ? {
            async resolveByPath(path) {
              resolved.push(path);
              return { id: 'ws-1' };
            },
          }
        : undefined;
    },
    tools: { register(tool) { tools.push(tool); } },
    systemPrompt: { context() {} },
    workingDirectory: { get: () => '/repo/x' },
  };
  return {
    apply: mod.apply,
    mod,
    tools,
    ctx,
    lookups,
    resolved,
    pluginHandlers,
    services,
    cleanup: () => rmSync(root, { recursive: true, force: true }),
  };
}

/** 桩桥收到的请求路径（含查询串）。用例靠它核对插件**真的**报了哪些账本事件。 */
const bridgeRequests = [];

/**
 * 回环桩桥：按路由回一份形状与真桥一致的 2xx。
 *
 * `context` 逐次改 `/context` 的返回（用例靠它造「库变了 / 没变」）；`routes` 覆盖某条
 * 路由的**整份回包或状态码**（effect 路由失败、experiment 分组这类一次性场景），
 * 返回 `{ status, body }` 或 null。
 *
 * 凭据是 `apply()` 里**当场**读的（`readCredentials(process.env)`），所以环境变量必须在
 * 装载之前设好；没凭据时工具会停在「记忆桥不可用」那一句上，根本走不到注册表——
 * 那样这条判据就测不到病根。
 */
async function withStubBridge(fn, context = () => ({}), routes = () => null) {
  bridgeRequests.length = 0;
  const server = createServer((req, res) => {
    bridgeRequests.push(String(req.url || ''));
    const url = new URL(req.url || '/', 'http://127.0.0.1');
    const route = url.pathname;
    const payload =
      route === '/v1/memory/context'
        ? {
            enabled: true,
            hits: [
              {
                id: 'm-1',
                title: '提交前跑检查',
                body: '正文',
                scope: 'general',
                verification: 'verified',
                updated_at: '',
                truncated: false,
              },
            ],
            text: '以下是本机保存的、与当前工作相关的记忆。\n\n[m-1] 提交前跑检查（通用偏好）\n提交前跑 npm run check',
            pending: [],
            ...context(url),
          }
        : route === '/v1/memory/read'
          ? {
              id: 'm-1',
              title: '提交前跑检查',
              body: '正文',
              scope: 'general',
              state: 'accepted',
              verification: 'verified',
              updated_at: '',
              use_count: 1,
            }
          : route === '/v1/memory/propose'
            ? { id: 'c-1', state: 'pending' }
            : route === '/v1/memory/effect'
              ? {
                  generated_at: '2026-11-01T03:22:11Z',
                  range_days: Number(url.searchParams.get('range_days') ?? 7),
                  history_files: 12,
                  latest_history: 'report-20261101-032211.json',
                  digest: '# 记忆效果快照\n\nL1：12 次注入、9 次携带记忆的请求。',
                }
              : { ok: true };
    const override = routes(route, url) ?? {};
    const body = JSON.stringify(override.body ?? payload);
    res.writeHead(override.status ?? 200, {
      'content-type': 'application/json',
      'content-length': Buffer.byteLength(body),
    });
    res.end(body);
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const previous = { url: process.env[URL_ENV], token: process.env[TOKEN_ENV] };
  process.env[URL_ENV] = `http://127.0.0.1:${server.address().port}`;
  process.env[TOKEN_ENV] = 'assembly-test-token';
  try {
    return await fn();
  } finally {
    if (previous.url === undefined) delete process.env[URL_ENV];
    else process.env[URL_ENV] = previous.url;
    if (previous.token === undefined) delete process.env[TOKEN_ENV];
    else process.env[TOKEN_ENV] = previous.token;
    await new Promise((resolve) => server.close(resolve));
  }
}

test('五个工具真的跑得起来，用的是用时现取的工作区注册表', async () => {
  await withStubBridge(async () => {
    const { apply, tools, ctx, lookups, resolved, cleanup } = await loadAssembly();
    try {
      apply(ctx);
      const byName = new Map(tools.map((tool) => [tool.name, tool]));
      assert.deepEqual(
        [...byName.keys()].sort(),
        ['memory_context', 'memory_effect', 'memory_propose', 'memory_read', 'memory_search'],
        '五个工具都要注册上'
      );
      const exec = { agent: { session: { id: 's1', header: { cwd: '/repo/x' } } } };
      assert.ok(!byName.get('memory_propose').parameters.body.required, 'structured experiences do not need a redundant body');

      const search = await byName.get('memory_search').execute({ query: '构建' }, exec);
      assert.equal(search.count, 1);
      const searchRequest = bridgeRequests.find(url => url.startsWith('/v1/memory/context'));
      assert.equal(new URL(searchRequest, 'http://127.0.0.1').searchParams.has('module_context'), false,
        '主动搜索继续用本实例原 ID，不能误入跨来源自动注入路径');
      assert.equal(search.hits[0].title, '提交前跑检查');

      const read = await byName.get('memory_read').execute({ id: 'm-1' }, exec);
      assert.equal(read.title, '提交前跑检查');
      assert.equal(read.use_count, 1);

      const proposed = await byName
        .get('memory_propose')
        .execute({ title: '标题', body: '正文', scope: 'general' }, exec);
      assert.equal(proposed.state, 'pending');
      const context = await byName.get('memory_context').execute({ kind: 'all', query: '构建' }, exec);
      assert.equal(context.enabled, true);
      for (const tool of tools) await assert.rejects(tool.execute({}, {}), /需要一个会话/);

      // **给模型看的那两段文字也要说中文**：工具输出原样拼 `scope` / `verification`，
      // 于是模型读到「（project · verified）」，而面板与注入块写的是「项目记忆 · 已验证」——
      // 模型可能把 `project` 原样讲给用户（2026-10-18 用户要求统一）。
      const searchText = byName.get('memory_search').output.render({ query: '构建' }, search)[0].text;
      assert.match(searchText, /通用偏好 · 已验证/, `搜索输出要用中文标签：${searchText}`);
      const readText = byName.get('memory_read').output.render({ id: 'm-1' }, read)[0].text;
      assert.match(readText, /通用偏好 · 已验证/, `读取输出要用中文标签：${readText}`);
      assert.ok(!/（general/.test(searchText + readText), '不许再把英文枚举拼给模型');

      // **分层路由**：记忆工具只查已批准记忆，原始会话历史要指向会话检索工具。
      // 零命中时尤其容易把「记忆里没有」误读成「以前没发生」，所以两句都要有。
      const searchDescription = byName.get('memory_search').description;
      assert.match(searchDescription, /raw session history/, `描述要划清边界：${searchDescription}`);
      assert.match(searchDescription, /session_search/, `描述要指路：${searchDescription}`);
      const emptyText = byName.get('memory_search').output.render(
        { query: 'x' },
        { enabled: true, count: 0, hits: [] },
      )[0].text;
      assert.match(emptyText, /原始会话历史/, `零命中不能暗示「以前没发生」：${emptyText}`);
      assert.match(emptyText, /session_search/, `零命中要指路：${emptyText}`);

      // **病根那条**：注册表必须是调用时从 `ctx` 现取的（`ctx.get`）。写成任何作用域里的
      // 变量时，三个工具各自抛 `ReferenceError: workspaceRegistry is not defined`——
      // 而「没抛这个错」本身证不了它用上了注册表，所以这里连 `resolveByPath` 的实参一起钉。
      assert.ok(lookups.includes('workspaceRegistry'), '注册表要 ctx.get 现取');
      assert.deepEqual(resolved, ['/repo/x', '/repo/x', '/repo/x', '/repo/x'], '四个需要项目坐标的工具都要拿它解析工作区 id');
    } finally {
      cleanup();
    }
  });
});

test('ACP 记忆在召回有效时可交给重试输入，成功确认后去重', async () => {
  let enabled = true;
  let text = '可重试的记忆';
  await withStubBridge(async () => {
    const { apply, ctx, pluginHandlers, services, cleanup } = await loadAssembly();
    try {
      apply(ctx);
      let preStep;
      const agent = {
        session: { id: 'memory-retry', header: { cwd: '/repo/x' } },
        ctx: {
          systemPrompt: { context() {} },
          on(event, callback) { if (event === 'agent/pre-step') preStep = callback; },
        },
      };
      pluginHandlers.get('agent/created')({ agent });
      const recallFor = services.get('xlinkMemoryRecallForInput');
      async function recall(turn, kind = 'enter') {
        const id = `input-${turn}`;
        await preStep({ agent, turn, step: 1, messages: [{ id, source: { kind: 'user', rpcId: id },
          content: [{ type: 'text', text: '继续' }] }] }, async () => ({ kind }));
        return recallFor(agent, id);
      }

      assert.equal(await recall(1, 'reject'), undefined);
      assert.equal((await recall(2)).text, text);
      const retry = await recall(3);
      assert.equal(retry.text, text);
      assert.equal(recallFor(agent, 'input-2'), undefined);
      retry.acknowledge();
      assert.equal(await recall(4), undefined);
      text = '还没送达的新记忆';
      assert.equal((await recall(5)).text, text);
      enabled = false;
      assert.equal(await recall(6), undefined);
    } finally {
      cleanup();
    }
  }, () => ({ enabled, text, generation: 1 }));
});

test('三处标签同一套词：面板 / 注入块（Rust） / 工具输出（插件）', async () => {
  const { mod, cleanup } = await loadAssembly();
  try {
    // ① 插件侧（工具输出）的词表。
    assert.deepEqual(mod.SCOPE_LABELS, { general: '通用偏好', project: '项目记忆' });
    assert.deepEqual(mod.VERIFICATION_LABELS, {
      verified: '已验证',
      unverified: '未验证',
      stale: '已过期',
    });

    // ② 面板侧（Vue）：验证三档必须逐字相同；范围那边面板给通用偏好多一句限定，
    //    所以比的是**词本身**。
    const { scopeText, verificationText } = await import('../../../ui/src/memory/memory.js');
    for (const [raw, label] of Object.entries(mod.VERIFICATION_LABELS)) {
      assert.equal(verificationText(raw), label, `面板的 ${raw} 要与工具输出同词`);
    }
    assert.equal(scopeText({ scope: 'project' }), mod.SCOPE_LABELS.project);
    assert.ok(
      scopeText({ scope: 'general' }).startsWith(mod.SCOPE_LABELS.general),
      '面板的通用偏好以同一个词开头'
    );

    // ③ 注入块（Rust）：那两组字面量在 `query.rs` 里，读源码比对。三处跨语言跨进程，
    //    没有共享模块可放，这条判据就是「同一个词」的唯一保证。
    const rust = readFileSync(new URL('../../../src-tauri/src/memory/query.rs', import.meta.url), 'utf8');
    for (const label of Object.values(mod.SCOPE_LABELS)) {
      assert.ok(rust.includes(`"${label}"`), `注入块里要有「${label}」`);
    }
    for (const label of Object.values(mod.VERIFICATION_LABELS)) {
      assert.ok(rust.includes(`"${label}"`), `注入块里要有「${label}」`);
    }
    assert.ok(!rust.includes('"本项目"'), '注入块不许再写「本项目」——面板叫「项目记忆」');
  } finally {
    cleanup();
  }
});

test('注入那条路也真的跑得起来：agent/created 注册贡献，pre-step 原样返回别人的决定', async () => {
  await withStubBridge(async () => {
    const { apply, ctx, pluginHandlers, cleanup } = await loadAssembly();
    try {
      apply(ctx);
      const contributions = [];
      const preSteps = [];
      const agent = {
        session: { id: 's1', header: { cwd: '/repo/x' } },
        ctx: {
          systemPrompt: { context(spec) { contributions.push(spec); } },
          on(event, cb) { if (event === 'agent/pre-step') preSteps.push(cb); },
        },
      };

      const created = pluginHandlers.get('agent/created');
      assert.equal(typeof created, 'function', 'agent/created 要挂上');
      created({ agent });

      assert.equal(contributions.length, 1, '每个会话注册一条运行上下文贡献');
      assert.equal(contributions[0].name, 'xlink.memory', '贡献名要与接线行同值');
      assert.equal(contributions[0].interpolate, false, '记忆正文里的 {{…}} 不许被当成提示变量');

      assert.equal(preSteps.length, 1, 'pre-step 要挂在 agent 作用域上');
      const decision = { allowed: true };
      const returned = await preSteps[0](
        {
          agent,
          messages: [{ source: { kind: 'user' }, content: [{ type: 'text', text: '构建前先跑检查' }] }],
          turn: 1,
          // 内核 payload 里有本回合内的步号；夹具按真实形状带字段。
          step: 0,
        },
        async () => decision
      );
      // **原样返回**：排序与拒绝归别的插件，记忆这条路只更新自己的缓存。
      assert.equal(returned, decision, 'pre-step 必须原样返回 next() 的决定');
      const automaticRequest = bridgeRequests.find(url => url.startsWith('/v1/memory/context'));
      assert.equal(new URL(automaticRequest, 'http://127.0.0.1').searchParams.get('module_context'), '1',
        '自动注入显式选择通用模块，避免影响搜索和提取 ID');
      // 桩桥回了非空正文 → 贡献的 `text()` 这时应当能读出它。**缓存的是桥渲染好的那段
      // 正文**，不是命中标题：标题只用于面板与徽标（`note` 路由），别把两者混起来。
      assert.match(String(contributions[0].text()), /提交前跑检查/, '这一步取到的记忆要进缓存');
    } finally {
      cleanup();
    }
  });
});

test('注入账本：pre-step 的 note 带上 kind/reason/turn/bytes/版本（注入才写环形）', async () => {
  await withStubBridge(async () => {
    const { apply, ctx, pluginHandlers, cleanup, mod } = await loadAssembly();
    try {
      apply(ctx);
      let preStep;
      const agent = {
        session: { id: 'ledger-session', header: { cwd: '/repo/x' } },
        ctx: {
          systemPrompt: { context() {} },
          on(event, cb) { if (event === 'agent/pre-step') preStep = cb; },
        },
      };
      pluginHandlers.get('agent/created')({ agent });
      await preStep(
        {
          agent,
          messages: [{ source: { kind: 'user' }, content: [{ type: 'text', text: '构建前先跑检查' }] }],
          turn: 3,
          step: 0,
        },
        async () => true
      );

      const noteUrl = bridgeRequests.find((url) => url.startsWith('/v1/memory/note'));
      assert.ok(noteUrl, 'pre-step 要向壳回报一次账本事件');
      const query = new URL(noteUrl, 'http://127.0.0.1').searchParams;
      assert.equal(query.get('kind'), 'inject');
      assert.equal(query.get('reason'), 'turn');
      assert.equal(query.get('turn'), '3');
      assert.equal(query.get('step'), '0', 'note 要带内核真实 step（不再是写死的 -1）');
      assert.equal(query.get('enabled'), '1');
      assert.equal(query.get('workspace_id'), 'ws-1', '账本也要用夹紧后的坐标');
      assert.ok(String(query.get('ids')).includes('m-1'), '账本带本次变化的记忆 id');
      assert.ok(Number(query.get('bytes')) > 0, '账本带本次 delta 的 UTF-8 字节数');
      // 版本从插件自身的 package.json 读：'unknown' 会让面板的版本表永远只有一行「未知」。
      assert.notEqual(mod.PLUGIN_VERSION, 'unknown', '版本必须真的读到 package.json');
      assert.equal(query.get('plugin_version'), mod.PLUGIN_VERSION);
      // 内核版本由壳按实例记录补；插件这一层不伪造它（不带参数 = 空）。
      assert.equal(query.get('kernel_version'), null);
    } finally {
      cleanup();
    }
  });
});

test('note 上报内核真实 step：inject 与 skip 都带，缺省才回 -1', async () => {
  let snapshot = { text: '记忆一', handoff_text: '', experience_text: '', generation: 1 };
  await withStubBridge(async () => {
    const { apply, ctx, pluginHandlers, cleanup } = await loadAssembly();
    try {
      apply(ctx);
      let preStep;
      const agent = {
        session: { id: 'step-session', header: { cwd: '/repo/x' } },
        ctx: {
          systemPrompt: { context() {} },
          on(event, cb) { if (event === 'agent/pre-step') preStep = cb; },
        },
      };
      pluginHandlers.get('agent/created')({ agent });
      // payload 按内核真实形状带 `step`（本回合内的步号）；不给字段 = 老内核。
      const payload = (step, turn) => ({
        agent,
        messages: [{ source: { kind: 'user' }, content: [{ type: 'text', text: '构建前先跑检查' }] }],
        turn,
        ...(step === undefined ? {} : { step }),
      });
      const lastNote = () => {
        const notes = bridgeRequests.filter((url) => url.startsWith('/v1/memory/note'));
        assert.ok(notes.length > 0, '这一步要有账本上报');
        return new URL(notes[notes.length - 1], 'http://127.0.0.1').searchParams;
      };

      await preStep(payload(2, 1), async () => true);
      assert.equal(lastNote().get('kind'), 'inject');
      assert.equal(lastNote().get('step'), '2', 'inject 要带内核真实 step');

      // 正文没变 → skip（no_change）：skip 那条上报同样要带真实 step。
      await preStep(payload(3, 2), async () => true);
      assert.equal(lastNote().get('kind'), 'skip');
      assert.equal(lastNote().get('reason'), 'no_change');
      assert.equal(lastNote().get('step'), '3', 'skip 也要带真实 step');

      // 老内核不交 step（或交了非整数）：回 -1，让壳侧退回按 turn 关联。
      snapshot = { ...snapshot, text: '记忆二', generation: 2 };
      await preStep(payload(undefined, 3), async () => true);
      assert.equal(lastNote().get('kind'), 'inject');
      assert.equal(lastNote().get('step'), '-1');
    } finally {
      cleanup();
    }
  }, () => snapshot);
});

test('读不到自身 package.json 时版本回 unknown，插件照常加载（版本是观测字段不是依赖）', async () => {
  await withStubBridge(async () => {
    const { mod, cleanup } = await loadAssembly({ withManifest: false });
    try {
      assert.equal(mod.PLUGIN_VERSION, 'unknown');
    } finally {
      cleanup();
    }
  });
});

/**
 * 同一回合的第 2 个 step：内核的 pre-step 是**每个 step** 跑一次，于是第 1 个 step 检索过
 * 之后，这一回合的后续 step 都不该再问桥。
 *
 * **它原来被报成 'budget'**——而「预算触顶」是十条里有十条是假的那一类：真耗尽要等
 * injections 到 8（还要再多两次库变化探测），同回合去抖却是每个多步回合都会发生。
 * 两个成因合成一个桶，面板的「预算触顶」提示就永远在骗人。
 */
test('跳过原因：同一回合的第 2 个 step 报 already_queried_this_turn，不报预算用尽', async () => {
  let snapshot = { text: '记忆-1', handoff_text: '交接-1', experience_text: '', generation: 1 };
  await withStubBridge(async () => {
    const { apply, ctx, pluginHandlers, cleanup } = await loadAssembly();
    try {
      apply(ctx);
      let preStep;
      const agent = {
        session: { id: 'same-turn-session', header: { cwd: '/repo/x' } },
        ctx: {
          systemPrompt: { context() {} },
          on(event, cb) { if (event === 'agent/pre-step') preStep = cb; },
        },
      };
      pluginHandlers.get('agent/created')({ agent });
      const messages = [{ source: { kind: 'user' }, content: [{ type: 'text', text: '第一回合' }] }];
      await preStep({ agent, messages, turn: 1 }, async () => true);
      await preStep({ agent, messages, turn: 1 }, async () => true);

      const notes = bridgeRequests.filter((url) => url.startsWith('/v1/memory/note'));
      const sameTurn = notes.filter(
        (url) => url.includes('kind=skip') && url.includes('reason=already_queried_this_turn')
      );
      assert.equal(sameTurn.length, 1, '同回合的第 2 个 step 要报 already_queried_this_turn');
      assert.equal(
        notes.filter((url) => url.includes('kind=skip') && url.includes('reason=budget_exhausted')).length,
        0,
        '同回合去抖不许报成预算用尽'
      );
    } finally {
      cleanup();
    }
  }, () => snapshot);
});

test('跳过原因：预算用尽后每会话只报一次 budget_exhausted，不逐回合打 HTTP', async () => {
  let snapshot = { text: '记忆-1', handoff_text: '交接-1', experience_text: '', generation: 1 };
  await withStubBridge(async () => {
    const { apply, ctx, pluginHandlers, cleanup } = await loadAssembly();
    try {
      apply(ctx);
      let preStep;
      const agent = {
        session: { id: 'budget-session', header: { cwd: '/repo/x' } },
        ctx: {
          systemPrompt: { context() {} },
          on(event, cb) { if (event === 'agent/pre-step') preStep = cb; },
        },
      };
      pluginHandlers.get('agent/created')({ agent });
      for (let turn = 1; turn <= 14; turn += 1) {
        snapshot = {
          text: `记忆-${turn}`,
          handoff_text: `交接-${turn}`,
          experience_text: '',
          generation: turn,
        };
        await preStep(
          {
            agent,
            messages: [{ source: { kind: 'user' }, content: [{ type: 'text', text: `第 ${turn} 回合` }] }],
            turn,
          },
          async () => true
        );
      }

      const notes = bridgeRequests.filter((url) => url.startsWith('/v1/memory/note'));
      // **桶名要逐字匹配**：子串匹配会把 'budget_exhausted' 与将来的 'budget_something' 混为一谈。
      const budget = notes.filter((url) => url.includes('kind=skip') && url.includes('reason=budget_exhausted'));
      assert.equal(budget.length, 1, 'budget_exhausted 每会话只报一次（不逐回合打 HTTP）');
      // 这一轮每回合只跑一个 step，所以不是「同回合已查过」——两个桶不许混。
      assert.equal(
        notes.filter((url) => url.includes('kind=skip') && url.includes('reason=already_queried_this_turn')).length,
        0,
        '预算耗尽不许报成同回合去抖'
      );
      assert.ok(budget[0].includes('bytes=0'), 'skip 的 bytes 恒 0');
      assert.ok(!budget[0].includes('ids='), 'skip 不带 id');
      // 前 10 个回合真的注入了：8 次回合预算 + 2 次库变化探测；之后才是预算跳过。
      const injected = notes.filter((url) => url.includes('kind=inject'));
      assert.equal(
        injected.length,
        MAX_INJECTIONS_PER_SESSION + MAX_LIBRARY_REFRESHES_PER_SESSION,
        '每一次真注入都要记一条，且预算耗尽后不再注入'
      );
    } finally {
      cleanup();
    }
  }, () => snapshot);
});

test('交接只随自身变化追加，记忆与经验刷新不重发交接，换目录立即清空旧项目', async () => {
  let snapshot = { text: '记忆一', handoff_text: '交接一', experience_text: '\n经验一', generation: 1 };
  await withStubBridge(async () => {
    const { apply, ctx, pluginHandlers, tools, cleanup } = await loadAssembly();
    let cwd = '/repo/x';
    ctx.workingDirectory.get = () => cwd;
    try {
      apply(ctx);
      let contribution, preStep;
      const agent = { session: { id: 'handoff-session', header: { cwd } }, ctx: {
        systemPrompt: { context(spec) { contribution = spec; } },
        on(event, cb) { if (event === 'agent/pre-step') preStep = cb; },
      } };
      pluginHandlers.get('agent/created')({ agent });
      const step = (turn) => preStep({ agent, messages: [{ source: { kind: 'user' }, content: [{ type: 'text', text: '情境' }] }], turn }, async () => true);
      await step(1);
      assert.equal(contribution.text(), '交接一\n\n记忆一\n经验一');
      await step(2);
      assert.equal(contribution.text(), '交接一\n\n记忆一\n经验一', '没变化就不生成另一份快照');
      snapshot = { ...snapshot, text: '记忆二', generation: 2 };
      await step(3);
      assert.equal(contribution.text(), '记忆二\n经验一', '记忆刷新不重发交接');
      for (const [turn, text] of [[4, '交接二'], [5, '交接三']]) {
        snapshot = { ...snapshot, handoff_text: text, generation: turn };
        await step(turn);
        assert.equal(contribution.text(), text);
      }
      snapshot = { ...snapshot, handoff_text: '交接四', generation: 6 };
      await step(6);
      assert.ok(!contribution.text().includes('交接四'), '交接复用首次一次加库变化两次的次数闸');
      const tool = tools.find((tool) => tool.name === 'memory_context');
      const value = await tool.execute({ kind: 'handoff' }, { agent });
      assert.equal(value.text, '交接四', '显式工具读取不受自动注入预算限制');
      cwd = '/repo/y';
      snapshot = { text: '', handoff_text: '', experience_text: '', generation: 7 };
      await step(7);
      assert.equal(contribution.text(), '', '预算用完也不能把旧交接留给新项目');
    } finally { cleanup(); }
  }, () => snapshot);
});

test('P2 对照实验：桩桥分组 control/treatment/停止恢复，分组事件每会话只报一次', async () => {
  const loaded = await loadAssembly();
  try {
    const { mod } = loaded;
    // control：第一次领取结果 active=true, cohort=control。
    const box = {
      experiment: null,
      // 真实流程里 agent/created 已经发起分配，pre-step 只 await 这一个 Promise。
      experimentAllocation: Promise.resolve({
        ok: true,
        value: { active: true, cohort: 'control', ends_at_ms: 42 },
      }),
      experimentCheckedTurn: -1,
      experimentReported: false,
      experimentControl: false,
    };
    const calls = [];
    const call = async (request) => {
      calls.push(request);
      return { ok: true, value: { active: true, cohort: 'control', ends_at_ms: 42 } };
    };
    await mod.settleExperiment({
      box,
      sessionId: 'session-control',
      turn: 1,
      credentials: { url: 'http://127.0.0.1:1', token: 't' },
      call,
    });
    assert.equal(box.experimentControl, true, 'control 会话必须被标记');
    assert.equal(box.experiment.cohort, 'control');
    const noteCalls = calls.filter((request) => request.route === 'note');
    assert.equal(noteCalls.length, 1, '分组事件只报一次');
    assert.equal(noteCalls[0].params.kind, 'experiment');
    assert.equal(noteCalls[0].params.reason, 'control');
    assert.equal(noteCalls[0].params.experiment, 'control');
    assert.equal(noteCalls[0].params.ids, '');

    // 同一会话重复确认：不再上报分组事件，但 control 仍成立。
    await mod.settleExperiment({
      box,
      sessionId: 'session-control',
      turn: 4,
      credentials: { url: 'http://127.0.0.1:1', token: 't' },
      call,
    });
    await mod.settleExperiment({
      box,
      sessionId: 'session-control',
      turn: 7,
      credentials: { url: 'http://127.0.0.1:1', token: 't' },
      call,
    });
    assert.equal(calls.filter((request) => request.route === 'note').length, 1);

    // 停止实验：control 每 3 turn 重查；桩桥回 active=false => 恢复普通流程。
    const stoppedCall = async () => ({ ok: true, value: { active: false, cohort: '' } });
    await mod.settleExperiment({
      box,
      sessionId: 'session-control',
      turn: 10,
      credentials: { url: 'http://127.0.0.1:1', token: 't' },
      call: stoppedCall,
    });
    assert.equal(box.experimentControl, false, '停止后 control 必须恢复');

    // treatment：不控制，但 inject/skip note 会带上 experiment=treatment。
    const treatmentBox = {
      experiment: null,
      experimentAllocation: Promise.resolve({
        ok: true,
        value: { active: true, cohort: 'treatment', ends_at_ms: 42 },
      }),
      experimentCheckedTurn: -1,
      experimentReported: false,
      experimentControl: false,
    };
    const treatmentCalls = [];
    await mod.settleExperiment({
      box: treatmentBox,
      sessionId: 'session-treatment',
      turn: 1,
      credentials: { url: 'http://127.0.0.1:1', token: 't' },
      call: async (request) => {
        treatmentCalls.push(request);
        return { ok: true, value: { active: true, cohort: 'treatment', ends_at_ms: 42 } };
      },
    });
    assert.equal(treatmentBox.experimentControl, false, 'treatment 不阻断注入');
    assert.equal(treatmentBox.experiment.cohort, 'treatment');
    assert.equal(treatmentCalls.filter((request) => request.route === 'note').length, 1);

    // 桥失败/未配置：不参与实验，保持原状；但 control 会话失败时要保持 control。
    const failedBox = { experiment: null, experimentAllocation: Promise.reject(new Error('bridge down')), experimentCheckedTurn: -1, experimentReported: false, experimentControl: false };
    await mod.settleExperiment({
      box: failedBox,
      sessionId: 'session-failed',
      turn: 1,
      credentials: { url: 'http://127.0.0.1:1', token: 't' },
      call: async () => { throw new Error('bridge down'); },
    });
    assert.equal(failedBox.experimentControl, false);
    assert.equal(failedBox.experiment, null);

    const controlBox = {
      experiment: { active: true, cohort: 'control' },
      experimentAllocation: null,
      experimentCheckedTurn: 0,
      experimentReported: true,
      experimentControl: true,
      experimentUnknown: false,
    };
    await mod.settleExperiment({
      box: controlBox,
      sessionId: 'session-control',
      turn: 3,
      credentials: { url: 'http://127.0.0.1:1', token: 't' },
      call: async () => ({ ok: false, reason: 'timeout' }),
    });
    assert.equal(controlBox.experimentControl, true, '桥失败后 control 不许被清掉');
    assert.equal(controlBox.experimentUnknown, true, '失败要留下未知标记以便重试');

    // 一次分配失败不算「没参与」：下个周期重试，成功后才恢复 treatment/control 状态。
    const retryBox = {
      experiment: null,
      experimentAllocation: Promise.resolve({ ok: false, reason: 'timeout' }),
      experimentCheckedTurn: 0,
      experimentReported: false,
      experimentControl: false,
      experimentUnknown: false,
    };
    await mod.settleExperiment({
      box: retryBox,
      sessionId: 'session-retry',
      turn: 1,
      credentials: { url: 'http://127.0.0.1:1', token: 't' },
      call: async () => ({ ok: true, value: { active: true, cohort: 'control', ends_at_ms: 42 } }),
    });
    assert.equal(retryBox.experimentUnknown, true, '首次分配失败要标未知');
    await mod.settleExperiment({
      box: retryBox,
      sessionId: 'session-retry',
      turn: 4,
      credentials: { url: 'http://127.0.0.1:1', token: 't' },
      call: async () => ({ ok: true, value: { active: true, cohort: 'control', ends_at_ms: 42 } }),
    });
    assert.equal(retryBox.experimentControl, true, '重试成功后恢复 control');
    assert.equal(retryBox.experimentUnknown, false);
  } finally {
    loaded.cleanup();
  }
});

test('memory_effect：合法窗口调桥取摘要，render 直接给 digest', async () => {
  await withStubBridge(async () => {
    const { apply, tools, ctx, cleanup } = await loadAssembly();
    try {
      apply(ctx);
      const tool = tools.find((candidate) => candidate.name === 'memory_effect');
      assert.ok(tool, 'memory_effect 要注册上');
      assert.deepEqual(tool.parameters.range_days.enum, [7, 30, 90]);
      assert.ok(!tool.parameters.range_days.required, 'range_days 可选，默认 7');
      assert.equal(tool.output.schema.additionalProperties, false);
      assert.deepEqual(
        Object.keys(tool.output.schema.properties).sort(),
        ['digest', 'generated_at', 'history_files', 'latest_history', 'range_days']
      );
      for (const property of Object.values(tool.output.schema.properties)) {
        assert.equal(property.required, true, '输出 schema 每个字段都 required（与返回值同形）');
      }
      const exec = { agent: { session: { id: 'effect-session', header: { cwd: '/repo/x' } } } };
      const value = await tool.execute({ range_days: 30 }, exec);
      assert.equal(value.range_days, 30, '窗口天数回显桥的返回值');
      assert.equal(value.generated_at, '2026-11-01T03:22:11Z');
      assert.equal(value.history_files, 12);
      assert.equal(value.latest_history, 'report-20261101-032211.json');
      assert.match(value.digest, /记忆效果快照/);
      const requested = bridgeRequests.find((url) => url.startsWith('/v1/memory/effect'));
      assert.ok(requested, '要真的调 /v1/memory/effect');
      assert.equal(new URL(requested, 'http://127.0.0.1').searchParams.get('range_days'), '30');
      assert.match(tool.output.render({}, value)[0].text, /记忆效果快照/, 'render 把摘要正文交给模型');
      // 不传 range_days → 7（工具参数描述里的默认值）。
      assert.equal((await tool.execute({}, exec)).range_days, 7);
    } finally {
      cleanup();
    }
  });
});

test('memory_effect：桥回 500 要抛错，不许编一份空摘要', async () => {
  await withStubBridge(
    async () => {
      const { apply, tools, ctx, cleanup } = await loadAssembly();
      try {
        apply(ctx);
        const tool = tools.find((candidate) => candidate.name === 'memory_effect');
        const exec = { agent: { session: { id: 'effect-fail', header: { cwd: '/repo/x' } } } };
        await assert.rejects(
          tool.execute({ range_days: 7 }, exec),
          /读取记忆效果失败：效果报告生成失败/
        );
      } finally {
        cleanup();
      }
    },
    () => ({}),
    (route) => (route === '/v1/memory/effect' ? { status: 500, body: { error: '效果报告生成失败' } } : null)
  );
});

test('memory_effect：control 组会话读摘要要被拒（连桥都不问）', async () => {
  await withStubBridge(
    async () => {
      const { apply, tools, ctx, pluginHandlers, cleanup } = await loadAssembly();
      try {
        apply(ctx);
        let preStep;
        const agent = {
          session: { id: 'effect-control', header: { cwd: '/repo/x' } },
          ctx: {
            systemPrompt: { context() {} },
            on(event, cb) { if (event === 'agent/pre-step') preStep = cb; },
          },
        };
        pluginHandlers.get('agent/created')({ agent });
        // 桩桥把分组派成 control：pre-step 的 settleExperiment 一步落定。
        await preStep(
          {
            agent,
            messages: [{ source: { kind: 'user' }, content: [{ type: 'text', text: '构建前先跑检查' }] }],
            turn: 1,
            step: 0,
          },
          async () => true
        );
        const before = bridgeRequests.filter((url) => url.startsWith('/v1/memory/effect')).length;
        const tool = tools.find((candidate) => candidate.name === 'memory_effect');
        await assert.rejects(tool.execute({}, { agent }), /对照实验/);
        assert.equal(
          bridgeRequests.filter((url) => url.startsWith('/v1/memory/effect')).length,
          before,
          'control 组连桥都不该问'
        );
      } finally {
        cleanup();
      }
    },
    () => ({}),
    (route) => (route === '/v1/memory/experiment' ? { body: { active: true, cohort: 'control', ends_at_ms: 42 } } : null)
  );
});

test('预算耗尽的新回合清空动态贡献，两通道独立且同回合不误清', async () => {
  let snapshot = {};
  await withStubBridge(async () => {
    const { apply, ctx, pluginHandlers, cleanup } = await loadAssembly();
    try {
      apply(ctx);
      let preStep;
      let contribution;
      const agent = {
        session: { id: 'expire-budget-session', header: { cwd: '/repo/x' } },
        ctx: {
          systemPrompt: { context(value) { contribution = value; } },
          on(event, cb) { if (event === 'agent/pre-step') preStep = cb; },
        },
      };
      pluginHandlers.get('agent/created')({ agent });
      const payload = turn => ({ agent, turn, messages: [
        { source: { kind: 'user' }, content: [{ type: 'text', text: `回合 ${turn}` }] },
      ] });
      for (let turn = 1; turn <= MAX_INJECTIONS_PER_SESSION + MAX_LIBRARY_REFRESHES_PER_SESSION; turn += 1) {
        snapshot = { text: `记忆-${turn}`, handoff_text: `交接-${turn}`, generation: turn };
        await preStep(payload(turn), async () => true);
        assert.match(contribution.text(), new RegExp(`记忆-${turn}`));
        if (turn === 3) {
          assert.match(contribution.text(), /交接-3/);
          const previous = contribution.text();
          await preStep(payload(turn), async () => true);
          assert.equal(contribution.text(), previous, '同回合多步去抖保留刚验证的内容');
        }
        if (turn > 3) assert.doesNotMatch(contribution.text(), /交接-/, '交接先耗尽，不能借记忆请求保留旧块');
      }
      const before = bridgeRequests.filter(path => path.startsWith('/v1/memory/context')).length;
      // 此时用户即便已经关掉桥，插件不会再请求它；安全行为是清空不能验证的动态块。
      snapshot = { enabled: false, text: '', handoff_text: '', generation: 99 };
      await preStep(payload(11), async () => true);
      assert.equal(contribution.text(), '', '两条通道耗尽时早退前必须清空动态贡献');
      await preStep(payload(12), async () => true);
      assert.equal(contribution.text(), '');
      assert.equal(bridgeRequests.filter(path => path.startsWith('/v1/memory/context')).length, before,
        '清块不新增请求、不恢复预算');
    } finally { cleanup(); }
  }, () => snapshot);
});


test('记忆字节预算先耗尽时，交接继续刷新也不能带回旧记忆', async () => {
  let snapshot = { text: 'M'.repeat(MAX_TOTAL_BYTES_PER_SESSION), handoff_text: '交接一', generation: 1 };
  await withStubBridge(async () => {
    const { apply, ctx, pluginHandlers, cleanup } = await loadAssembly();
    try {
      apply(ctx);
      let preStep;
      let contribution;
      const agent = {
        session: { id: 'expire-byte-budget', header: { cwd: '/repo/x' } },
        ctx: {
          systemPrompt: { context(value) { contribution = value; } },
          on(event, cb) { if (event === 'agent/pre-step') preStep = cb; },
        },
      };
      pluginHandlers.get('agent/created')({ agent });
      const payload = turn => ({ agent, turn, messages: [] });
      await preStep(payload(1), async () => true);
      assert.match(contribution.text(), /MMMM/);
      snapshot = { text: '不能重新注入', handoff_text: '交接二', generation: 2 };
      await preStep(payload(2), async () => true);
      assert.equal(contribution.text(), '交接二');
      assert.doesNotMatch(contribution.text(), /MMMM|不能重新注入/);
    } finally { cleanup(); }
  }, () => snapshot);
});

test('侧聊专用 preset 会话不注册记忆上下文、不挂 pre-step、不请求记忆桥，工具亦拒绝调用', async () => {
  await withStubBridge(async () => {
    const { apply, ctx, tools, pluginHandlers, cleanup } = await loadAssembly();
    try {
      apply(ctx);
      const contributions = [];
      const preSteps = [];
      const sideAgent = {
        session: { id: 'side-chat-1', header: { cwd: '/repo/x', agentPreset: 'xlink-side-chat' } },
        ctx: {
          systemPrompt: { context(spec) { contributions.push(spec); } },
          on(event, cb) { if (event === 'agent/pre-step') preSteps.push(cb); },
        },
      };
      const beforeRequests = bridgeRequests.length;
      pluginHandlers.get('agent/created')({ agent: sideAgent, source: 'startup' });
      assert.equal(contributions.length, 0, '侧聊会话不得注册记忆上下文贡献');
      assert.equal(preSteps.length, 0, '侧聊会话不得挂载 pre-step');
      assert.equal(bridgeRequests.length, beforeRequests, '侧聊会话创建不得触发记忆桥请求');

      const searchTool = tools.find((tool) => tool.name === 'memory_search');
      await assert.rejects(
        () => searchTool.execute({ query: '检查' }, { agent: sideAgent }),
        /侧聊会话不启用记忆工具/,
      );
      assert.equal(bridgeRequests.length, beforeRequests, '侧聊会话调记忆工具被拦下时不得请求记忆桥');
    } finally {
      cleanup();
    }
  });
});
