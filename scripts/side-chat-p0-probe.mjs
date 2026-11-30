#!/usr/bin/env node
/**
 * 侧聊 P0 探针：在临时 DSH home、临时 profile 与两个同名假模型端点上，核对
 * `docs/features/side-chat/design.md` §4 的能力闸门。
 *
 * 为什么必须真跑：设计文档要求区分「源码核对」与「假端点协议验证」。本脚本只读
 * 已安装内核目录，所有写入落在 `mkdtemp` 出来的临时 home；不碰用户真实 home、
 * 浏览器 profile 或凭据。
 *
 * 每条断言的 ok 表示「设计要求是否被满足」，不是「现象是否出现」。
 * 退出码：0 = P0 通过；2 = 探针跑完但闸门未通过；1 = 环境/启动失败。
 *
 * 用法：node scripts/side-chat-p0-probe.mjs [--kernel <dir>] [--report <file>] [--keep]
 */
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { createServer } from 'node:http';
import { mkdir, mkdtemp, readdir, rm, stat, writeFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

export const MODEL_ID = 'same-model';
export const PROFILE = 'web';

/** 从内核 stdout 取出带启动 token 的入口地址。 */
export function parseLaunchUrl(text) {
  const match = /dsh web:\s+(https?:\/\/\S+)/u.exec(text);
  return match?.[1] ?? null;
}

/** 语义化版本比较：数字段逐段比，预发布版本小于同号正式版。 */
export function compareVersions(left, right) {
  const split = (value) => {
    const [core, prerelease = ''] = String(value).split('-', 2);
    return { core: core.split('.').map(Number), prerelease };
  };
  const a = split(left);
  const b = split(right);
  for (let index = 0; index < Math.max(a.core.length, b.core.length); index += 1) {
    const delta = (a.core[index] ?? 0) - (b.core[index] ?? 0);
    if (delta !== 0) return delta;
  }
  if (a.prerelease === b.prerelease) return 0;
  if (a.prerelease === '') return 1;
  if (b.prerelease === '') return -1;
  return a.prerelease.localeCompare(b.prerelease, 'en', { numeric: true });
}

/** 在已安装内核目录名里挑最高版本；调用方负责确认目录里有内核入口。 */
export function newestKernel(names) {
  return names
    .filter((name) => /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/u.test(name))
    .sort((left, right) => compareVersions(right, left))[0] ?? null;
}

/** 临时 profile 的 patch：两个同名模型路由 + 指向 fake-a 的部署默认模型。 */
export function buildProfilePatch({ portA, portB, model = MODEL_ID }) {
  const provider = (id, name, port, env) => [
    `    - id: p0-${id}`,
    "      name: '@deepseek-ai/dsh-llm-pi-ai/provider'",
    '      config:',
    `        provider: ${id}`,
    `        displayName: ${name}`,
    `        apiKeyEnv: ${env}`,
    '        api: openai-completions',
    `        baseURL: http://127.0.0.1:${port}/v1`,
    '        models:',
    `          - id: ${model}`,
  ];
  return [
    '# P0 探针生成：只写临时 profile。',
    '- id: agent-default-model',
    '  config:',
    '    provider: fake-a',
    `    model: ${model}`,
    '- insert:',
    ...provider('fake-a', 'Fake A', portA, 'P0_FAKE_A_KEY'),
    ...provider('fake-b', 'Fake B', portB, 'P0_FAKE_B_KEY'),
    '',
  ].join('\n');
}

/** 汇总断言：每条 P0 条目是它下面全部断言的与。 */
export function evaluate(findings) {
  const items = new Map();
  for (const finding of findings) {
    const entry = items.get(finding.item) ?? { item: finding.item, ok: true, checks: [] };
    entry.ok = entry.ok && finding.ok;
    entry.checks.push({ ok: finding.ok, detail: finding.detail });
    items.set(finding.item, entry);
  }
  const list = [...items.values()];
  return { ok: list.every((entry) => entry.ok), items: list };
}

const P0_ITEMS = {
  1: 'P0-1 空白开启：打开与选模型零请求，首问不带父历史、不启用工具',
  2: 'P0-2 路由隔离：两个同名模型独立路由，profile 默认不变',
  3: 'P0-3 临时与转正：临时不进正式列表，转正前后同一 ID',
};

async function freePort() {
  const server = createServer();
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

/** 假 OpenAI 兼容端点：记录请求体，流式回一条固定文本。 */
async function startFakeProvider(label) {
  const requests = [];
  const server = createServer((request, response) => {
    let body = '';
    request.on('data', (chunk) => { body += chunk; });
    request.on('end', () => {
      if (request.method === 'POST' && request.url?.endsWith('/chat/completions')) {
        requests.push(body === '' ? {} : JSON.parse(body));
        response.writeHead(200, { 'content-type': 'text/event-stream' });
        const chunk = (delta, finish) => `data: ${JSON.stringify({
          id: 'p0', object: 'chat.completion.chunk', created: 0, model: MODEL_ID,
          choices: [{ index: 0, delta, finish_reason: finish }],
        })}\n\n`;
        response.write(chunk({ role: 'assistant', content: `${label}-pong` }, null));
        response.write(chunk({}, 'stop'));
        response.write(`data: ${JSON.stringify({
          id: 'p0', object: 'chat.completion.chunk', created: 0, model: MODEL_ID,
          choices: [], usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 },
        })}\n\n`);
        response.write('data: [DONE]\n\n');
        response.end();
        return;
      }
      if (request.method === 'GET' && request.url?.endsWith('/models')) {
        response.writeHead(200, { 'content-type': 'application/json' });
        response.end(JSON.stringify({ data: [{ id: MODEL_ID }] }));
        return;
      }
      response.writeHead(404);
      response.end();
    });
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  return {
    requests,
    port: server.address().port,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

/** 启动内核 web profile，等到它打印带 token 的入口地址。 */
async function startKernel({ kernelDir, home, workspace, port }) {
  const bin = join(kernelDir, 'node_modules/@deepseek-ai/dsh/lib/bin.js');
  // 探针必须自成一体：真实提供方密钥不进临时内核，避免任何一次请求打到外部服务。
  const env = { ...process.env };
  for (const key of Object.keys(env)) {
    if (/^(?:DEEPSEEK|OPENAI|ANTHROPIC|MINIMAX|GEMINI|AZURE|QWEN|MOONSHOT)_/u.test(key)) delete env[key];
  }
  const child = spawn(process.execPath, [bin, 'web', '--no-open', '--port', String(port)], {
    cwd: workspace,
    env: {
      ...env,
      DSH_HOME: home,
      DSH_PROFILE: PROFILE,
      P0_FAKE_A_KEY: 'p0-a',
      P0_FAKE_B_KEY: 'p0-b',
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let output = '';
  const url = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`内核启动超时：\n${output.slice(-2000)}`)), 120000);
    const settle = (error, value) => {
      clearTimeout(timer);
      if (error) reject(error); else resolve(value);
    };
    const read = (chunk) => {
      output += String(chunk);
      const found = parseLaunchUrl(output);
      if (found !== null) settle(null, found);
    };
    child.stdout.on('data', read);
    child.stderr.on('data', read);
    child.once('exit', (code) => settle(new Error(`内核提前退出（${code}）：\n${output.slice(-2000)}`)));
  });
  const stop = async () => {
    if (child.exitCode !== null) return;
    child.kill('SIGTERM');
    await new Promise((resolve) => {
      const timer = setTimeout(() => { child.kill('SIGKILL'); resolve(); }, 10000);
      child.once('exit', () => { clearTimeout(timer); resolve(); });
    });
  };
  return { url, stop, output: () => output };
}

/** 用入口 token 换浏览器 Cookie，再按内核的 client-request 信封调 Remote 方法。 */
async function connect(baseUrl) {
  const exchange = await fetch(baseUrl, { redirect: 'manual' });
  const setCookie = exchange.headers.getSetCookie?.() ?? [exchange.headers.get('set-cookie') ?? ''];
  const cookie = setCookie[0].split(';')[0];
  if (cookie === '') throw new Error(`入口地址没有签发 Cookie（HTTP ${exchange.status}）`);
  const origin = new URL(baseUrl).origin;
  const call = async (method, args) => {
    const rpcId = randomUUID();
    const response = await fetch(`${origin}/api/${method}`, {
      method: 'POST',
      headers: { 'content-type': 'application/json', cookie },
      body: JSON.stringify({ type: 'client-request', rpcId, method, payload: { args } }),
    });
    const envelope = JSON.parse(await response.text());
    if (envelope.type !== 'server-response' || envelope.rpcId !== rpcId) {
      throw new Error(`${method}: 信封不匹配（HTTP ${response.status}）`);
    }
    if (envelope.result.ok !== true) {
      throw new Error(`${method}: ${envelope.result.error.code}: ${envelope.result.error.message}`);
    }
    return envelope.result.value;
  };
  return { call };
}

async function rowOf(api, sessionId) {
  const list = await api.call('session/list', { _request: {} });
  return list.items.find((item) => item.sessionId === sessionId);
}

async function waitForTurn(api, sessionId, hasTurnRequest = () => true, timeoutMs = 90000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const row = await rowOf(api, sessionId);
    if (row !== undefined && row.running === false && row.blank === false && hasTurnRequest()) return row;
    if (Date.now() > deadline) throw new Error(`会话 ${sessionId} 未在时限内完成一轮`);
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

/** 按内容定位真正的一轮请求；首问之后内核还会单独发一次标题请求，不能用 at(-1) 判定。 */
function turnRequest(requests, needle) {
  return requests.find((body) => JSON.stringify(body).includes(needle));
}

/** 等后台保存的部署默认值落定；返回是否在时限内变成期望值。 */
async function waitForDefault(api, provider, timeoutMs = 10000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const catalog = await api.call('session/modelCatalog', {});
    if (catalog.default.provider === provider) return catalog;
    if (Date.now() > deadline) return null;
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
}

function hasToolDefinitions(requestBody) {
  return Array.isArray(requestBody?.tools) && requestBody.tools.length > 0;
}

async function main() {
  const argv = process.argv.slice(2);
  const flag = (name) => {
    const index = argv.indexOf(name);
    return index === -1 ? undefined : argv[index + 1];
  };
  const keep = argv.includes('--keep');
  const reportPath = flag('--report');
  const xlinkHome = process.env.DSH_XLINK_HOME ?? join(homedir(), '.dsh-xlink');
  const kernelsRoot = join(xlinkHome, 'dsh', 'desktop', 'kernels');
  let kernelDir = flag('--kernel');
  if (kernelDir === undefined) {
    const installed = newestKernel(await readdir(kernelsRoot).catch(() => []));
    if (installed === null) throw new Error(`没有找到已安装内核：${kernelsRoot}（可用 --kernel 指定）`);
    kernelDir = join(kernelsRoot, installed);
  }
  await stat(join(kernelDir, 'node_modules/@deepseek-ai/dsh/lib/bin.js'));

  const root = await mkdtemp(join(tmpdir(), 'side-chat-p0-'));
  const home = join(root, 'home');
  const workspace = join(root, 'workspace');
  await mkdir(home, { recursive: true });
  await mkdir(workspace, { recursive: true });
  const fakeA = await startFakeProvider('fake-a');
  const fakeB = await startFakeProvider('fake-b');
  const port = await freePort();
  const findings = [];
  const record = (item, ok, detail) => findings.push({ item, ok, detail });
  const requireSetup = (condition, message) => {
    if (!condition) throw new Error(`探针前置条件不成立：${message}`);
  };
  let kernel;
  try {
    // 第一次启动只为了从模板种出 profile；随后写入两个假提供方再重启。
    kernel = await startKernel({ kernelDir, home, workspace, port });
    await kernel.stop();
    await writeFile(join(home, 'profiles', PROFILE, 'cordis.patch.yml'), buildProfilePatch({
      portA: fakeA.port, portB: fakeB.port,
    }));
    kernel = await startKernel({ kernelDir, home, workspace, port });
    const api = await connect(kernel.url);

    const catalog = await api.call('session/modelCatalog', {});
    const providers = catalog.groups.map((group) => group.id);
    requireSetup(providers.includes('fake-a') && providers.includes('fake-b'),
      `两个假提供方未挂载：${JSON.stringify(providers)}`);
    requireSetup(catalog.groups.every((group) => group.models.some((model) => model.id === MODEL_ID)),
      '两个提供方没有同名模型');
    requireSetup(catalog.default.provider === 'fake-a' && catalog.default.model === MODEL_ID,
      `部署默认模型不是 fake-a/${MODEL_ID}`);

    const parent = await api.call('session/create', { request: { cwd: workspace } });
    const parentMarker = `P0-PARENT-${randomUUID()}`;
    await api.call('session/prompt', { request: {
      requestId: randomUUID(), sessionId: parent.sessionId, mode: 'queue',
      content: [{ type: 'text', text: `${parentMarker} 只属于主会话` }],
    } });
    await waitForTurn(api, parent.sessionId, () => turnRequest(fakeA.requests, parentMarker) !== undefined);
    requireSetup(turnRequest(fakeA.requests, parentMarker) !== undefined, '主会话的一轮请求没有到达 fake-a');

    // P0-1：打开侧聊与选模型都不应触发模型请求。
    const requestsBeforeOpen = fakeA.requests.length + fakeB.requests.length;
    const side = await api.call('session/create', { request: { cwd: workspace } });
    await api.call('session/selectModel', { request: {
      sessionId: side.sessionId, provider: 'fake-b', model: MODEL_ID,
    } });
    record(1, fakeA.requests.length + fakeB.requests.length === requestsBeforeOpen,
      '创建会话与选模型没有触发任何模型请求');

    // P0-2：侧聊选模型不应改写部署默认值。
    const movedDefault = await waitForDefault(api, 'fake-b');
    record(2, movedDefault === null,
      movedDefault === null
        ? '选模型后部署默认值仍是 fake-a'
        : `选模型后部署默认值被改写成 ${movedDefault.default.provider}/${movedDefault.default.model}`);

    await api.call('session/prompt', { request: {
      requestId: randomUUID(), sessionId: side.sessionId, mode: 'queue',
      content: [{ type: 'text', text: '侧聊第一问' }],
    } });
    await waitForTurn(api, side.sessionId, () => turnRequest(fakeB.requests, '侧聊第一问') !== undefined);
    const sideBody = turnRequest(fakeB.requests, '侧聊第一问');
    record(2, sideBody !== undefined, '侧聊请求按所选路由到达 fake-b');
    record(1, sideBody !== undefined && !hasToolDefinitions(sideBody),
      sideBody === undefined ? '侧聊没有发出模型请求，无法判定工具'
        : `侧聊请求体${hasToolDefinitions(sideBody) ? `带有 ${sideBody.tools.length} 个工具定义` : '不带工具定义'}`);
    const sideText = JSON.stringify(sideBody ?? {});
    record(1, !sideText.includes(parentMarker),
      sideText.includes(parentMarker) ? '侧聊请求带上了主会话内容' : '侧聊请求不含主会话内容');
    const sideRequests = fakeB.requests.filter((body) => JSON.stringify(body).includes('侧聊第一问'));
    record(3, sideRequests.length === 1, sideRequests.length === 1
      ? '侧聊只发了一轮模型请求，没有额外的标题生成请求'
      : `同一问题触发了 ${sideRequests.length} 次模型请求：内核自动生成了标题（设计 §3.3 要求不调用模型生成标题）`);

    // P0-2：改过侧聊模型后，新建的「跟随默认」会话被路由到哪一端。
    const follower = await api.call('session/create', { request: { cwd: workspace } });
    await api.call('session/prompt', { request: {
      requestId: randomUUID(), sessionId: follower.sessionId, mode: 'queue',
      content: [{ type: 'text', text: '跟随默认的新会话' }],
    } });
    await waitForTurn(api, follower.sessionId,
      () => turnRequest(fakeA.requests, '跟随默认的新会话') !== undefined
        || turnRequest(fakeB.requests, '跟随默认的新会话') !== undefined);
    const followerOnA = turnRequest(fakeA.requests, '跟随默认的新会话') !== undefined
      && turnRequest(fakeB.requests, '跟随默认的新会话') === undefined;
    record(2, followerOnA,
      followerOnA
        ? '跟随默认的新会话仍走 fake-a'
        : '跟随默认的新会话被改道到 fake-b（侧聊选择污染了部署默认）');

    // P0-3：已发消息的临时会话会不会出现在正式列表。
    const sideRow = await rowOf(api, side.sessionId);
    record(3, sideRow?.origin !== undefined || sideRow?.blank === true,
      `侧聊会话列表行：blank=${sideRow?.blank} origin=${sideRow?.origin ?? 'none'}`
      + (sideRow?.origin === undefined && sideRow?.blank === false ? '（会出现在正式列表）' : ''));

    // P0-3：能否直接创建空白的 side 会话。
    const blank = await api.call('session/create', { request: { cwd: workspace } });
    let blankRejected = null;
    try {
      await api.call('session/fork', { request: { sessionId: blank.sessionId, origin: 'side' } });
    } catch (error) {
      blankRejected = String(error.message);
    }
    record(3, blankRejected === null,
      blankRejected === null
        ? '空白会话可以 fork 出 side 子会话'
        : `空白会话不能 fork 出 side 子会话：${blankRejected.slice(0, 100)}`);

    // P0-3：side 只能由 fork 产生，而 fork 会复制父会话已完成前缀。
    const forked = await api.call('session/fork', { request: { sessionId: parent.sessionId, origin: 'side' } });
    const forkedRow = await rowOf(api, forked.sessionId);
    record(3, forkedRow?.origin === 'side', `side 子会话 origin=${forkedRow?.origin ?? 'none'}（正式列表会隐藏）`);
    const events = await api.call('session/events', { request: {
      address: { kind: 'session', sessionId: forked.sessionId },
    } });
    const inherited = JSON.stringify(events);
    record(3, !inherited.includes(parentMarker),
      inherited.includes(parentMarker) ? 'fork 出的 side 会话复制了父会话历史' : 'side 会话不复制父会话历史');

    // P0-3：改标题能否让 side 会话转正。
    await api.call('session/rename', { request: { sessionId: forked.sessionId, title: '转正测试' } });
    const renamedRow = await rowOf(api, forked.sessionId);
    record(3, renamedRow?.origin === undefined,
      `改名后 side 子会话 origin=${renamedRow?.origin ?? 'none'}（undefined 才算转正）`);

    // P0-3：重启后临时状态仍可找回。
    await kernel.stop();
    kernel = await startKernel({ kernelDir, home, workspace, port });
    const restarted = await connect(kernel.url);
    const afterRestart = await rowOf(restarted, forked.sessionId);
    record(3, afterRestart !== undefined, '重启后仍能从原生会话列表找回 side 会话');
  } finally {
    await kernel?.stop().catch(() => {});
    await fakeA.close();
    await fakeB.close();
    if (keep) console.log(`临时目录保留：${root}`);
    else await rm(root, { recursive: true, force: true });
  }

  const verdict = evaluate(findings);
  const lines = [`侧聊 P0 探针 · 内核 ${kernelDir}`, ''];
  for (const [item, title] of Object.entries(P0_ITEMS)) {
    const entry = verdict.items.find((candidate) => String(candidate.item) === item);
    lines.push(`  ${title}：${entry?.ok === true ? '通过' : '未通过'}`);
    for (const check of entry?.checks ?? []) lines.push(`    ${check.ok ? '✓' : '✗'} ${check.detail}`);
  }
  lines.push('', verdict.ok ? '结论：P0 通过。' : '结论：P0 未通过，按 design.md §4 不开始发布实现。');
  console.log(lines.join('\n'));
  if (reportPath !== undefined) {
    // 报告保留两个假端点收到的实际请求体：设计 §4 要求记录真实请求，而不只是结论。
    const evidence = { requests: { 'fake-a': fakeA.requests, 'fake-b': fakeB.requests } };
    await writeFile(reportPath, `${JSON.stringify({ kernel: kernelDir, verdict, findings, evidence }, null, 2)}\n`);
  }
  process.exitCode = verdict.ok ? 0 : 2;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    console.error(`侧聊 P0 探针失败：${error?.stack ?? error}`);
    process.exitCode = 1;
  });
}
