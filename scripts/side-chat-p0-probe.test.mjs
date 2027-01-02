import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import test from 'node:test';
import {
  MODEL_ID,
  P0_ITEMS,
  buildProbeEnv,
  buildProfilePatch,
  compareVersions,
  connect,
  evaluate,
  newestKernel,
  parseLaunchUrl,
} from './side-chat-p0-probe.mjs';

test('目录仅在 404 时回退，拒绝访问和旧路由故障保留请求与状态码', async (t) => {
  const calls = [];
  let status = 404;
  const server = createServer(async (req, res) => {
    if (req.method === 'GET') return res.writeHead(200, { 'set-cookie': 'probe=test' }).end();
    let body = '';
    for await (const chunk of req) body += chunk;
    const { rpcId, method } = JSON.parse(body);
    calls.push(method);
    if (method === 'models/catalog') return res.writeHead(status).end();
    if (calls.length > 2) return res.writeHead(502).end('<html>gateway</html>');
    res.end(JSON.stringify({ type: 'server-response', rpcId, result: { ok: true, value: 'legacy' } }));
  });
  t.after(() => server[Symbol.asyncDispose]());
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const api = await connect(`http://127.0.0.1:${server.address().port}`);
  assert.equal(await api.call('models/catalog', {}), 'legacy');
  status = 403;
  await assert.rejects(api.call('models/catalog', {}), /models\/catalog .*\/api\/models\/catalog.*HTTP 403/u);
  status = 404;
  await assert.rejects(api.call('models/catalog', {}), /session\/modelCatalog .*\/api\/session\/modelCatalog.*HTTP 502/u);
  assert.deepEqual(calls, ['models/catalog', 'session/modelCatalog', 'models/catalog', 'models/catalog', 'session/modelCatalog']);
});

test('搜索仅在旧接口 404 时切换到流式接口，收齐各批次并拒绝中途断流', async (t) => {
  let status = 200;
  const server = createServer(async (req, res) => {
    if (req.method === 'GET') return res.writeHead(200, { 'set-cookie': 'probe=test' }).end();
    let body = '';
    for await (const chunk of req) body += chunk;
    const { rpcId } = JSON.parse(body);
    res.writeHead(status).end(JSON.stringify({ type: 'server-response', rpcId, result: { ok: true, value: 'legacy' } }));
  });
  t.after(() => server[Symbol.asyncDispose]());
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const origin = `http://127.0.0.1:${server.address().port}`;
  const api = await connect(origin);
  const args = { request: { query: '测试' } };
  const search = () => api.call('session/search', args);
  let closed = 0;
  const originalSocket = globalThis.WebSocket;
  t.after(() => { globalThis.WebSocket = originalSocket; });
  globalThis.WebSocket = class {
    constructor(url, { headers }) {
      assert.equal(url.href, origin.replace('http:', 'ws:') + '/api/remote.mux');
      assert.deepEqual(headers, { cookie: 'probe=test', origin });
      queueMicrotask(() => this.onopen());
    }
    send(data) {
      const { streamId, endpoint, payload } = JSON.parse(data);
      assert.equal(endpoint, 'session/searchStream');
      assert.deepEqual(payload, { args });
      const item = (value) => this.onmessage({ data: JSON.stringify({ type: 'item', streamId, value }) });
      for (const sessionId of ['a', 'b']) item({ type: 'matches', items: [{ sessionId }] });
      if (closed) this.onclose();
      else item({ type: 'done', available: true, complete: true });
    }
    close() { closed++; }
  };
  assert.equal(await search(), 'legacy');
  status = 403;
  await assert.rejects(search(), /HTTP 403/u);
  status = 404;
  assert.deepEqual((await search()).items, [{ sessionId: 'a' }, { sessionId: 'b' }]);
  await assert.rejects(search(), /提前断开/u);
  assert.equal(closed, 2);
});

test('只从内核 stdout 里取带 token 的入口地址', () => {
  assert.equal(parseLaunchUrl('dsh web: http://127.0.0.1:4599/?token=abc\n'), 'http://127.0.0.1:4599/?token=abc');
  assert.equal(parseLaunchUrl('booting...\ndsh web: http://127.0.0.1:1/?token=x'), 'http://127.0.0.1:1/?token=x');
  assert.equal(parseLaunchUrl('dsh web: 未就绪'), null);
  assert.equal(parseLaunchUrl(''), null);
});

test('内核版本按数字段与预发布段比较，正式版大于同号预发布版', () => {
  assert.ok(compareVersions('0.2.3-alpha.3', '0.2.3-alpha.2') > 0);
  assert.ok(compareVersions('0.2.10', '0.2.9') > 0);
  assert.ok(compareVersions('0.2.3', '0.2.3-rc.1') > 0);
  assert.ok(compareVersions('0.2.3-rc.1', '0.2.3') < 0);
  assert.equal(compareVersions('0.2.3-alpha.3', '0.2.3-alpha.3'), 0);
});

test('在已安装目录里挑最高版本，忽略非版本目录', () => {
  assert.equal(newestKernel(['0.2.3-alpha.2', '0.2.3-alpha.3', 'tmp', '0.2.2-rc.5']), '0.2.3-alpha.3');
  assert.equal(newestKernel(['not-a-version']), null);
  assert.equal(newestKernel([]), null);
});

test('临时 profile 的 patch 挂两个同名模型路由，默认指向 fake-a，并支持插入受管插件条目', () => {
  const patch = buildProfilePatch({
    portA: 1111,
    portB: 2222,
    pluginEntries: [
      { id: 'xlink-memory', name: '../../extensions/builtin/memory/probe/host/index.js' },
      { id: 'xlink-side-chat', name: '../../extensions/builtin/side-chat/probe/host/index.js' },
    ],
  });
  assert.match(patch, /provider: fake-a/u);
  assert.match(patch, /provider: fake-b/u);
  assert.match(patch, /baseURL: http:\/\/127\.0\.0\.1:1111\/v1/u);
  assert.match(patch, /baseURL: http:\/\/127\.0\.0\.1:2222\/v1/u);
  assert.match(patch, /apiKeyEnv: P0_FAKE_A_KEY/u);
  assert.equal(patch.split(`- id: ${MODEL_ID}`).length - 1, 2);
  assert.match(patch, /- id: agent-default-model\n  config:\n    provider: fake-a/u);
  assert.match(patch, /- id: xlink-memory\n\s+name: "\.\.\/\.\.\/extensions\/builtin\/memory\/probe\/host\/index\.js"/u);
  assert.match(patch, /- id: xlink-side-chat\n\s+name: "\.\.\/\.\.\/extensions\/builtin\/side-chat\/probe\/host\/index\.js"/u);
});

test('P0′ 定义了 6 组条目，且任一断言不通过就整体不通过', () => {
  assert.deepEqual(Object.keys(P0_ITEMS), ['1', '2', '3', '4', '5', '6']);
  const passing = evaluate([
    { item: 1, ok: true, detail: 'a' },
    { item: 1, ok: true, detail: 'b' },
  ]);
  assert.equal(passing.ok, true);
  assert.equal(passing.items.length, 1);
  const failing = evaluate([
    { item: 1, ok: true, detail: 'a' },
    { item: 2, ok: false, detail: 'b' },
  ]);
  assert.equal(failing.ok, false);
  assert.deepEqual(failing.items.map((entry) => entry.ok), [true, false]);
});

test('buildProbeEnv 采用白名单隔离，不泄露宿主机真实凭据或真实 HOME', () => {
  const env = buildProbeEnv({
    baseEnv: {
      PATH: '/usr/bin',
      HOME: '/real/home',
      USERPROFILE: 'C:\\Users\\real',
      OPENAI_API_KEY: 'secret-openai',
      CUSTOM_LEAK: 'secret-leak',
      DSH_XLINK_HOME: '/real/xlink',
    },
    home: '/tmp/probe-home',
    bridge: { url: 'http://127.0.0.1:9999', token: 'tok' },
  });
  assert.equal(env.HOME, '/tmp/probe-home');
  assert.equal(env.USERPROFILE, '/tmp/probe-home');
  assert.equal(env.DSH_HOME, '/tmp/probe-home');
  assert.equal(env.DSH_XLINK_BUILTIN_BRIDGE_URL, 'http://127.0.0.1:9999');
  assert.equal(env.OPENAI_API_KEY, undefined);
  assert.equal(env.CUSTOM_LEAK, undefined);
  assert.equal(env.DSH_XLINK_HOME, undefined);
});
