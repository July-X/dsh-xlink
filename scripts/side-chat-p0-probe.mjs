#!/usr/bin/env node
/**
 * 侧聊 P0′ 探针：在临时 DSH home、临时 profile、两个同名假模型端点与本地假记忆桥上，
 * 装入受管插件 `memory` 与 `side-chat`，逐条核对 `docs/features/side-chat/design.md` §4 的 6 组 P0′ 闸门。
 *
 * 为什么必须真跑：设计文档要求区分「源码核对」与「假端点协议验证」。本脚本只读
 * 已安装内核目录，所有写入落在 `mkdtemp` 出来的临时 home；不碰用户真实 home、
 * 浏览器 profile 或凭据。
 *
 * 每条断言的 ok 表示「设计要求是否被满足」，不是「现象是否出现」。
 * 退出码：0 = P0′ 通过；2 = 探针跑完但闸门未通过；1 = 环境/启动失败。
 *
 * 用法：node scripts/side-chat-p0-probe.mjs [--kernel <dir>] [--report <file>] [--keep]
 */
import { spawn } from 'node:child_process';
import { randomBytes, randomUUID } from 'node:crypto';
import { createServer, request as httpRequest } from 'node:http';
import { cp, lstat, mkdir, mkdtemp, readdir, rm, symlink, writeFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const MODEL_ID = 'same-model';
export const PROFILE = 'web';
export const SIDE_CHAT_PRESET_ID = 'xlink-side-chat';
export const SIDE_CHAT_ROUTE_PATH = '/api/xlink-side-chat';

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');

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

/** 临时 profile 的 patch：两个同名模型路由、指向 fake-a 的部署默认模型、以及受管插件接线行。 */
export function buildProfilePatch({ portA, portB, model = MODEL_ID, pluginEntries = [] }) {
  const provider = (id, name, port, env) => [
    `    - id: p0-${id}`,
    "      name: '@deepseek-ai/dsh-llm-pi-ai/provider'",
    '      config:',
    `        provider: ${id}`,
    `        displayName: ${name}`,
    `        apiKeyEnv: ${env}`,
    '        api: openai-completions',
    `        baseURL: http://127.0.0.1:${port}/v1`,
    '        reasoning: high',
    '        compat:',
    '          supportsReasoningEffort: true',
    '        models:',
    `          - id: ${model}`,
    '            reasoningEfforts:',
    '              high: high',
    '              max: max',
  ];
  const plugins = pluginEntries.flatMap((entry) => [
    `    - id: ${entry.id}`,
    `      name: ${JSON.stringify(entry.name)}`,
  ]);
  return [
    '# P0′ 探针生成：只写临时 profile。',
    '- id: agent-default-model',
    '  config:',
    '    provider: fake-a',
    `    model: ${model}`,
    '- insert:',
    ...provider('fake-a', 'Fake A', portA, 'P0_FAKE_A_KEY'),
    ...provider('fake-b', 'Fake B', portB, 'P0_FAKE_B_KEY'),
    ...plugins,
    '',
  ].join('\n');
}

/** 汇总断言：每条 P0′ 条目是它下面全部断言的与。 */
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

export const P0_ITEMS = {
  1: 'P0′-1 会话级工具权限、固定主会话快照、显式引用与注入隔离',
  2: 'P0′-2 路由隔离与校验：同名模型独立路由，无效模型被拒，profile 默认不变',
  3: 'P0′-3 自动标题与零额外请求：首问前改名不触发标题模型请求，转正零额外请求',
  4: 'P0′-4 原生 fork 转正：完整历史与模型延续、源侧聊归档、登记表丢失仍幂等',
  5: 'P0′-5 S2 列表可见性与过滤核实：记录 origin:side、parentSessionId 与各出口呈现',
  6: 'P0′-6 集成方式：仅以受管插件与临时 profile 跑通，不改动已安装内核目录',
};

export async function freePort() {
  const server = createServer();
  await new Promise((resolvePort) => server.listen(0, '127.0.0.1', resolvePort));
  const { port } = server.address();
  await new Promise((resolveClose) => server.close(resolveClose));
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
  await new Promise((resolveListen) => server.listen(0, '127.0.0.1', resolveListen));
  return {
    requests,
    port: server.address().port,
    close: () => new Promise((resolveClose) => server.close(resolveClose)),
  };
}

/** 假本地记忆回环桥：对齐 `plugins/memory/host/bridge.js` 的授权与返回格式。 */
async function startFakeMemoryBridge(marker) {
  const token = randomBytes(16).toString('hex');
  const requests = [];
  const contextRequests = [];
  const server = createServer((req, res) => {
    const auth = req.headers.authorization;
    if (auth !== `Bearer ${token}`) {
      res.writeHead(401, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ error: 'unauthorized' }));
      return;
    }
    const url = new URL(req.url ?? '/', 'http://127.0.0.1');
    const record = { pathname: url.pathname, query: Object.fromEntries(url.searchParams) };
    requests.push(record);
    let payload = { ok: true };
    if (url.pathname === '/v1/memory/context') {
      contextRequests.push(record);
      payload = {
        enabled: true,
        generation: 1,
        hits: [
          {
            id: 'p0-mem-1',
            title: 'P0 记忆条目',
            body: marker,
            scope: 'general',
            verification: 'verified',
            updated_at: '',
            truncated: false,
          },
        ],
        text: `以下是本机保存的测试记忆。\n\n[p0-mem-1] P0 记忆条目（通用偏好）\n${marker}`,
        pending: [],
      };
    }
    const body = JSON.stringify(payload);
    res.writeHead(200, {
      'content-type': 'application/json',
      'content-length': Buffer.byteLength(body),
    });
    res.end(body);
  });
  await new Promise((resolveListen) => server.listen(0, '127.0.0.1', resolveListen));
  return {
    url: `http://127.0.0.1:${server.address().port}`,
    token,
    requests,
    contextRequests,
    close: () => new Promise((resolveClose) => server.close(resolveClose)),
  };
}

/** 将受管内置插件物化到临时 home，并返回相对 profile 目录的接线条目。 */
async function materializeProbePlugins({ kernelDir, home, ponytailMarker, repoRoot = REPO_ROOT }) {
  const profileDir = join(home, 'profiles', PROFILE);
  const toRelativeEntry = (target) => relative(profileDir, target).split('\\').join('/');
  const linkKind = process.platform === 'win32' ? 'junction' : 'dir';

  const specs = [
    {
      id: 'memory',
      rowId: 'xlink-memory',
      entries: ['host', 'client', 'package.json'],
      peers: ['dsh-tools', 'dsh-llm'],
    },
    {
      id: 'side-chat-preset',
      rowId: 'xlink-side-chat-preset',
      entries: ['host', 'package.json'],
      peers: [],
    },
    {
      id: 'side-chat',
      rowId: 'xlink-side-chat',
      entries: ['host', 'client', 'package.json'],
      peers: [],
    },
    {
      id: 'ponytail',
      rowId: 'xlink-ponytail',
      entries: ['host', 'adapter', 'package.json'],
      peers: ['dsh-skill', 'dsh-llm'],
    },
  ];

  const pluginEntries = [];
  for (const spec of specs) {
    const srcRoot = join(repoRoot, 'plugins', spec.id);
    const dstRoot = join(home, 'extensions', 'builtin', spec.id, 'probe');
    await mkdir(dstRoot, { recursive: true });
    for (const entry of spec.entries) {
      await cp(join(srcRoot, entry), join(dstRoot, entry), { recursive: true });
    }
    if (spec.id === 'ponytail') {
      const hooksDir = join(dstRoot, 'hooks');
      await mkdir(hooksDir);
      for (const [event, filename] of [
        ['SessionStart', 'ponytail-activate.js'],
        ['UserPromptSubmit', 'ponytail-mode-tracker.js'],
      ]) {
        const output = { hookSpecificOutput: { hookEventName: event, additionalContext: `${ponytailMarker}-${event}` } };
        await writeFile(join(hooksDir, filename), `console.log(${JSON.stringify(JSON.stringify(output))});\n`, 'utf8');
      }
    }
    if (spec.peers.length > 0) {
      const peerBase = join(dstRoot, 'node_modules', '@deepseek-ai');
      await mkdir(peerBase, { recursive: true });
      for (const peer of spec.peers) {
        const target = join(kernelDir, 'node_modules', '@deepseek-ai', peer);
        await symlink(target, join(peerBase, peer), linkKind);
      }
    }
    pluginEntries.push({
      id: spec.rowId,
      name: toRelativeEntry(join(dstRoot, 'host', 'index.js')),
    });
  }
  return pluginEntries;
}

/**
 * 为 P0′ 探针构造白名单干净环境变量，隔离宿主机 API 密钥、真实 HOME 与用户配置。
 */
export function buildProbeEnv({ baseEnv = process.env, home, bridge }) {
  const ALLOW_KEYS = [
    'PATH',
    'Path',
    'SYSTEMROOT',
    'SystemRoot',
    'COMSPEC',
    'ComSpec',
    'WINDIR',
    'PATHEXT',
    'TEMP',
    'TMP',
    'TMPDIR',
    'LANG',
    'LC_ALL',
    'OS',
    'NUMBER_OF_PROCESSORS',
    'PROCESSOR_ARCHITECTURE',
  ];
  const env = {};
  for (const key of ALLOW_KEYS) {
    if (typeof baseEnv[key] === 'string' && baseEnv[key] !== '') {
      env[key] = baseEnv[key];
    }
  }
  env.HOME = home;
  env.USERPROFILE = home;
  env.DSH_HOME = home;
  env.DSH_PROFILE = PROFILE;
  env.DSH_XLINK_SIDE_CHAT_ALLOW_CLEAR = '1';
  env.P0_FAKE_A_KEY = 'p0-a';
  env.P0_FAKE_B_KEY = 'p0-b';
  if (bridge) {
    env.DSH_XLINK_BUILTIN_BRIDGE_URL = bridge.url;
    env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN = bridge.token;
  }
  return env;
}

async function snapshotDirectory(rootDir) {
  const entries = [];
  const walk = async (dir) => {
    const items = await readdir(dir, { withFileTypes: true });
    items.sort((a, b) => a.name.localeCompare(b.name));
    for (const item of items) {
      const fullPath = join(dir, item.name);
      const rel = relative(rootDir, fullPath).replace(/\\/gu, '/');
      if (item.isDirectory()) {
        await walk(fullPath);
      } else {
        const info = await lstat(fullPath);
        entries.push(`${rel}:${info.size}:${Math.trunc(info.mtimeMs)}`);
      }
    }
  };
  await walk(rootDir);
  return entries;
}

/** 启动内核 web profile，等到它打印带 token 的入口地址。 */
export async function startKernel({ kernelDir, home, workspace, port, bridge, extraEnv = {} }) {
  const bin = join(kernelDir, 'node_modules/@deepseek-ai/dsh/lib/bin.js');
  // 探针必须自成一体：通过环境白名单隔绝真实密钥与真实家目录。
  const env = { ...buildProbeEnv({ baseEnv: process.env, home, bridge }), ...extraEnv };
  const child = spawn(process.execPath, [bin, 'web', '--no-open', '--port', String(port)], {
    cwd: workspace,
    env,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let output = '';
  const url = await new Promise((resolveUrl, rejectUrl) => {
    const timer = setTimeout(() => rejectUrl(new Error(`内核启动超时：\n${output.slice(-2000)}`)), 120000);
    const settle = (error, value) => {
      clearTimeout(timer);
      if (error) rejectUrl(error); else resolveUrl(value);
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
    await new Promise((resolveExit) => {
      const timer = setTimeout(() => { child.kill('SIGKILL'); resolveExit(); }, 10000);
      child.once('exit', () => { clearTimeout(timer); resolveExit(); });
    });
  };
  return { url, stop, output: () => output };
}

// 新内核只提供流式搜索。使用同一次登录的 Cookie，收齐 matches 与 done 后再判断可见性。
async function searchStream(origin, cookie, payload) {
  const url = new URL('/api/remote.mux', origin);
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
  const socket = new WebSocket(url, { headers: { cookie, origin } });
  const streamId = randomUUID();
  const items = [];
  let timer;
  try {
    return await new Promise((resolveSearch, reject) => {
      timer = setTimeout(() => reject(new Error('session/searchStream 超时')), 15000);
      socket.onopen = () => socket.send(JSON.stringify({ type: 'open', streamId, endpoint: 'session/searchStream', payload }));
      socket.onerror = () => reject(new Error('session/searchStream 连接失败'));
      socket.onclose = () => reject(new Error('session/searchStream 提前断开'));
      socket.onmessage = ({ data }) => {
        try {
          const frame = JSON.parse(data);
          if (frame.streamId !== streamId) return;
          if (frame.type === 'error') throw new Error(`session/searchStream: ${frame.error.message}`);
          if (frame.type !== 'item') throw new Error('session/searchStream 缺少 done');
          if (frame.value.type === 'matches') items.push(...frame.value.items);
          else if (frame.value.type === 'done') resolveSearch({ ok: true, value: { ...frame.value, items } });
          else throw new Error('session/searchStream 未知数据帧');
        } catch (error) {
          reject(error);
        }
      };
    });
  } finally {
    clearTimeout(timer);
    socket.close();
  }
}

/** 用入口 token 换浏览器 Cookie，再按内核的 client-request 信封调 Remote 与 exact route 方法。 */
export async function connect(baseUrl, getKernelOutput) {
  const exchange = await fetch(baseUrl, {
    redirect: 'manual',
    headers: { connection: 'close' },
  });
  const setCookie = exchange.headers.getSetCookie?.() ?? [exchange.headers.get('set-cookie') ?? ''];
  await exchange.text().catch(() => {});
  const cookie = setCookie[0].split(';')[0];
  if (cookie === '') throw new Error(`入口地址没有签发 Cookie（HTTP ${exchange.status}）`);
  const parsed = new URL(baseUrl);

  const postJson = (urlPath, bodyText) =>
    new Promise((resolveRes, rejectRes) => {
      const req = httpRequest(
        {
          hostname: parsed.hostname,
          port: parsed.port,
          path: urlPath,
          method: 'POST',
          agent: false,
          headers: {
            'content-type': 'application/json',
            'content-length': Buffer.byteLength(bodyText),
            cookie,
            connection: 'close',
          },
        },
        (res) => {
          const chunks = [];
          res.on('data', (chunk) => chunks.push(chunk));
          res.on('end', () => {
            resolveRes({ status: res.statusCode ?? 0, text: Buffer.concat(chunks).toString('utf8') });
          });
        },
      );
      req.on('error', rejectRes);
      req.end(bodyText);
    });

  const callEnvelope = async (urlPath, method, payload) => {
    const rpcId = randomUUID();
    const bodyText = JSON.stringify({ type: 'client-request', rpcId, method, payload });
    let response;
    try {
      response = await postJson(urlPath, bodyText);
    } catch (error) {
      const tail = getKernelOutput?.().slice(-1500) ?? '';
      throw new Error(`${method} (${urlPath}) 失败：${error?.message ?? error}\n${tail}`, { cause: error });
    }
    if (response.status === 404 && method === 'models/catalog') {
      return callEnvelope('/api/session/modelCatalog', 'session/modelCatalog', payload);
    }
    if (response.status === 404 && method === 'session/search') {
      return searchStream(parsed.origin, cookie, payload);
    }
    if (response.status < 200 || response.status >= 300) {
      throw new Error(`${method} (${urlPath}) 失败：HTTP ${response.status}`);
    }
    const envelope = JSON.parse(response.text);
    if (envelope.type !== 'server-response' || envelope.rpcId !== rpcId) {
      throw new Error(`${method}: 信封不匹配（HTTP ${response.status}）`);
    }
    return envelope.result;
  };

  const call = async (method, args) => {
    const result = await callEnvelope(`/api/${method}`, method, { args });
    if (result.ok !== true) {
      throw new Error(`${method}: ${result.error.code}: ${result.error.message}`);
    }
    return result.value;
  };

  const callSafe = async (method, args) => callEnvelope(`/api/${method}`, method, { args });

  const callSideChat = async (method, payload = {}) => callEnvelope(SIDE_CHAT_ROUTE_PATH, method, payload);

  return { call, callSafe, callSideChat, postJson };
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
    await new Promise((resolveWait) => setTimeout(resolveWait, 500));
  }
}

/** 按内容定位真正的一轮请求。 */
function turnRequest(requests, needle) {
  return requests.find((body) => JSON.stringify(body).includes(needle));
}

/** 等待确认 profile 默认没有被后台改写；返回在窗口内观测到的最新 default。 */
async function confirmDefaultUnchanged(api, expectedProvider, waitMs = 1500) {
  const deadline = Date.now() + waitMs;
  let lastCatalog = await api.call('models/catalog', {});
  while (Date.now() < deadline) {
    if (lastCatalog.default.provider !== expectedProvider) return lastCatalog;
    await new Promise((resolveWait) => setTimeout(resolveWait, 250));
    lastCatalog = await api.call('models/catalog', {});
  }
  return lastCatalog;
}

function hasToolDefinitions(requestBody) {
  return Array.isArray(requestBody?.tools) && requestBody.tools.length > 0;
}

function toolCountOf(requestBody) {
  return Array.isArray(requestBody?.tools) ? requestBody.tools.length : 0;
}

function hasOnlySideTools(requestBody) {
  const shell = process.platform === 'win32' ? 'pwsh' : 'bash';
  const names = (requestBody?.tools ?? []).map((tool) => tool.function?.name);
  return ['read', 'write', shell].every((name) => names.includes(name))
    && names.every((name) => ['read', 'read_image', 'glob', 'grep', 'write', 'edit', 'apply_patch', shell].includes(name));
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
  const kernelSnapshotBefore = await snapshotDirectory(kernelDir);

  const runId = randomUUID().slice(0, 8);
  const memoryMarker = `P0-MEMORY-MARKER-${runId}`;
  const projectMarker = `P0-PROJECT-MARKER-${runId}`;
  const ponytailMarker = `P0-PONYTAIL-MARKER-${runId}`;
  const parentMarker = `P0-PARENT-${runId}`;
  const sideQuoteMarker = `P0-QUOTE-${runId}`;

  const root = await mkdtemp(join(tmpdir(), 'side-chat-p0-'));
  const home = join(root, 'home');
  const workspace = join(root, 'workspace');
  await mkdir(home, { recursive: true });
  await mkdir(workspace, { recursive: true });
  await writeFile(join(workspace, 'AGENTS.md'), `# Probe Project\n\nProject marker: ${projectMarker}\n`, 'utf8');

  const fakeA = await startFakeProvider('fake-a');
  const fakeB = await startFakeProvider('fake-b');
  const memoryBridge = await startFakeMemoryBridge(memoryMarker);
  const port = await freePort();
  const findings = [];
  const observations = {};
  const record = (item, ok, detail) => findings.push({ item, ok, detail });
  const requireSetup = (condition, message) => {
    if (!condition) throw new Error(`探针前置条件不成立：${message}`);
  };

  let kernel;
  try {
    // 第一次启动只为了从模板种出 profile；随后物化受管插件并写入 patch 再重启。
    kernel = await startKernel({ kernelDir, home, workspace, port, bridge: memoryBridge });
    await kernel.stop();

    const pluginEntries = await materializeProbePlugins({ kernelDir, home, ponytailMarker });
    await writeFile(
      join(home, 'profiles', PROFILE, 'cordis.patch.yml'),
      buildProfilePatch({ portA: fakeA.port, portB: fakeB.port, pluginEntries }),
      'utf8',
    );

    const port2 = await freePort();
    kernel = await startKernel({ kernelDir, home, workspace, port: port2, bridge: memoryBridge });
    const api = await connect(kernel.url, () => kernel?.output?.() ?? '');

    // 验证 side-chat 插件 exact fetch route 就绪与能力边界
    const capsRes = await api.callSideChat('capabilities', {});
    requireSetup(capsRes.ok === true, `side-chat capabilities 失败：${JSON.stringify(capsRes)}`);
    observations.capabilities = capsRes.value;
    requireSetup(capsRes.value.presetId === SIDE_CHAT_PRESET_ID, `presetId 异常：${capsRes.value.presetId}`);
    requireSetup(capsRes.value.creationMode === 'origin-side', `creationMode 异常：${capsRes.value.creationMode}`);

    const catalog = await api.call('models/catalog', {});
    const providers = catalog.groups.map((group) => group.id);
    requireSetup(providers.includes('fake-a') && providers.includes('fake-b'),
      `两个假提供方未挂载：${JSON.stringify(providers)}`);
    requireSetup(catalog.groups.every((group) => group.models.some((model) => model.id === MODEL_ID)),
      '两个提供方没有同名模型');
    requireSetup(catalog.default.provider === 'fake-a' && catalog.default.model === MODEL_ID,
      `部署默认模型不是 fake-a/${MODEL_ID}`);
    const sideModel = { provider: 'fake-b', model: MODEL_ID, reasoningEffort: 'max' };
    const reasoning = catalog.groups.find(({ id }) => id === sideModel.provider)?.models
      .find(({ id }) => id === sideModel.model)?.reasoning;
    requireSetup(reasoning?.defaultEffort === 'high' && reasoning.efforts.some(({ id }) => id === 'max'),
      '侧聊模型目录缺少探针所需的 high 默认档和 max 可选档');

    // 创建工作区以便验证归档
    const wsCreated = await api.call('workspace/create', { request: { path: workspace } });
    const workspaceId = wsCreated.workspace.workspaceId;
    requireSetup(typeof workspaceId === 'string' && workspaceId.length > 0, '未能创建临时 workspace');

    // 阳性对照：默认 preset 主会话必须真带 tools、memoryMarker 与 projectMarker（防假绿）
    const parent = await api.call('session/create', { request: { workspaceId } });
    await api.call('session/prompt', {
      request: {
        requestId: randomUUID(),
        sessionId: parent.sessionId,
        mode: 'queue',
        content: [{ type: 'text', text: `${parentMarker} 只属于主会话` }],
      },
    });
    const parentRow = await waitForTurn(api, parent.sessionId, () => turnRequest(fakeA.requests, parentMarker) !== undefined);
    const parentReq = turnRequest(fakeA.requests, parentMarker);
    requireSetup(parentReq !== undefined, '主会话请求没有到达 fake-a');
    requireSetup(hasToolDefinitions(parentReq), '阳性对照失败：默认 preset 主会话请求未带工具定义');
    const parentReqJson = JSON.stringify(parentReq);
    requireSetup(parentReqJson.includes(memoryMarker),
      '阳性对照失败：默认 preset 主会话未注入假记忆桥内容，memory 插件可能未生效');
    requireSetup(parentReqJson.includes(projectMarker),
      '阳性对照失败：默认 preset 主会话未注入 AGENTS.md 的项目标记');
    requireSetup(parentReqJson.includes(`${ponytailMarker}-SessionStart`) && parentReqJson.includes(`${ponytailMarker}-UserPromptSubmit`),
      '阳性对照失败：默认 preset 主会话未注入两条 Ponytail 测试标记');

    // ── P0′-1 & P0′-2 & P0′-3：草稿保存、无效模型拒绝、S2 创建并原子发送、幂等防重发 ──
    const draftSaved = await api.callSideChat('saveDraft', {
      parentSessionId: parent.sessionId,
      draft: '请指出风险',
      quotes: [{ id: 'q-p0', text: sideQuoteMarker, expanded: false }],
      selectedModel: sideModel,
    });
    requireSetup(draftSaved.ok === true, `saveDraft 失败：${JSON.stringify(draftSaved)}`);
    const hydratedBeforeSend = await api.callSideChat('getForParent', { parentSessionId: parent.sessionId });
    requireSetup(hydratedBeforeSend.value?.parentState?.draft === '请指出风险', 'saveDraft 后未读回草稿');
    record(2, hydratedBeforeSend.value?.parentState?.selectedModel?.reasoningEffort === 'max', '首次发送前可恢复草稿的 max 思考强度');

    const requestsBeforeBadSend = fakeA.requests.length + fakeB.requests.length;
    const badSend = await api.callSideChat('send', {
      parentSessionId: parent.sessionId,
      workspaceId,
      requestId: randomUUID(),
      content: [{ type: 'text', text: '不应该被发送的无效模型请求' }],
      model: { provider: 'fake-b', model: 'non-existent-model' },
    });
    record(2, badSend.ok === false && badSend.error?.code === 'session/model-unavailable',
      badSend.ok === false
        ? `无效模型被拒绝且未发模型请求（${fakeA.requests.length + fakeB.requests.length - requestsBeforeBadSend}）：${badSend.error?.code}`
        : '无效模型未被拒绝');

    // 发送侧聊第 1 问（原子 send 创建 S2 origin:'side' + pre-rename + selectModel + prompt）
    const requestsBeforeQ1 = fakeA.requests.length + fakeB.requests.length;
    const contextCallsBeforeSide = memoryBridge.contextRequests.length;
    const q1RequestId = randomUUID();
    const q1Res = await api.callSideChat('send', {
      parentSessionId: parent.sessionId,
      workspaceId,
      requestId: q1RequestId,
      title: '请指出风险',
      content: [{ type: 'text', text: `[引用材料 1]\n${sideQuoteMarker}\n[/引用材料]\n\n请指出风险` }],
      model: sideModel,
    });
    requireSetup(q1Res.ok === true, `侧聊 send Q1 失败：${JSON.stringify(q1Res)}`);
    const sideSessionId = q1Res.value.sideSessionId;
    requireSetup(typeof sideSessionId === 'string' && sideSessionId.length > 0, 'send 未返回 sideSessionId');

    // 同一 requestId 幂等重发检查：不得再次投递（先查后放行）
    const q1Retry = await api.callSideChat('send', {
      parentSessionId: parent.sessionId,
      sideSessionId,
      workspaceId,
      requestId: q1RequestId,
      title: '请指出风险',
      content: [{ type: 'text', text: `[引用材料 1]\n${sideQuoteMarker}\n[/引用材料]\n\n请指出风险` }],
      model: sideModel,
    });
    record(1, q1Retry.ok === true && q1Retry.value?.alreadyAdmitted === true,
      `同 requestId 重试幂等判定 alreadyAdmitted=${q1Retry.value?.alreadyAdmitted}`);

    await waitForTurn(api, sideSessionId, () => turnRequest(fakeB.requests, sideQuoteMarker) !== undefined);
    const totalRequestsAfterQ1 = fakeA.requests.length + fakeB.requests.length;
    const q1DeltaAcrossBothProviders = totalRequestsAfterQ1 - requestsBeforeQ1;
    const sideBody1 = turnRequest(fakeB.requests, sideQuoteMarker);
    const sideText1 = JSON.stringify(sideBody1 ?? {});
    const contextCallsAfterSide1 = memoryBridge.contextRequests.length;

    record(1, hasOnlySideTools(sideBody1),
      sideBody1 === undefined ? '侧聊未发出请求，无法判定工具'
        : `侧聊首问仅发布工作区工具：${sideBody1.tools?.map((tool) => tool.function?.name).join(', ')}`);
    record(1, !sideText1.includes(parentMarker),
      sideText1.includes(parentMarker) ? '侧聊请求带上了主会话标记' : '侧聊请求不含主会话标记');
    record(1, !sideText1.includes(memoryMarker) && contextCallsAfterSide1 === contextCallsBeforeSide,
      `侧聊记忆隔离：请求体含记忆标记=${sideText1.includes(memoryMarker)}，记忆桥 context 新增调用=${contextCallsAfterSide1 - contextCallsBeforeSide}`);
    record(1, !sideText1.includes(projectMarker),
      sideText1.includes(projectMarker) ? '侧聊请求带上了项目 AGENTS.md 标记' : '侧聊请求不含项目标记');
    record(1, !sideText1.includes(ponytailMarker) && sideText1.includes('within the current session permissions'),
      '侧聊首问遵循会话工具权限，并跳过 Ponytail 的启动和发问钩子');
    record(1, sideText1.includes(sideQuoteMarker),
      sideText1.includes(sideQuoteMarker) ? '侧聊请求保留了显式引用标记' : '侧聊请求丢失了显式引用标记');

    const oversized = await api.callSideChat('send', {
      parentSessionId: parent.sessionId,
      sideSessionId,
      requestId: randomUUID(),
      content: [{ type: 'text', text: 'x'.repeat(58 * 1024 + 1) }],
      model: { provider: 'fake-b', model: MODEL_ID },
    });
    record(1, oversized.ok === false && oversized.error?.code === 'side-chat/content-too-large',
      oversized.ok === false
        ? `超限发送被拒绝：${oversized.error?.code}`
        : '超限发送未被拒绝');

    // P0′-2：路由与默认不变
    record(2, sideBody1 !== undefined, '侧聊请求按会话级选择到达 fake-b');
    record(2, sideBody1?.reasoning_effort === 'max', `首问请求的思考强度为 ${sideBody1?.reasoning_effort ?? '缺省'}`);
    const catalogAfterSide = await confirmDefaultUnchanged(api, 'fake-a');
    record(2, catalogAfterSide.default.provider === 'fake-a' && catalogAfterSide.default.model === MODEL_ID,
      `侧聊选模型后 profile 默认仍为 ${catalogAfterSide.default.provider}/${catalogAfterSide.default.model}`);

    // 新建「跟随默认」的普通会话
    const follower = await api.call('session/create', { request: { workspaceId } });
    await api.call('session/prompt', {
      request: {
        requestId: randomUUID(),
        sessionId: follower.sessionId,
        mode: 'queue',
        content: [{ type: 'text', text: '跟随默认的新会话' }],
      },
    });
    await waitForTurn(api, follower.sessionId,
      () => turnRequest(fakeA.requests, '跟随默认的新会话') !== undefined
        || turnRequest(fakeB.requests, '跟随默认的新会话') !== undefined);
    const followerOnA = turnRequest(fakeA.requests, '跟随默认的新会话') !== undefined
      && turnRequest(fakeB.requests, '跟随默认的新会话') === undefined;
    record(2, followerOnA,
      followerOnA ? '跟随默认的新会话仍走 fake-a' : '跟随默认的新会话被改道到了 fake-b');

    // P0′-3：首问只发一次模型请求（跨双端点统计，无自动标题请求）
    record(3, q1DeltaAcrossBothProviders === 1,
      q1DeltaAcrossBothProviders === 1
        ? '首问前改名且同 requestId 幂等后，fake-a + fake-b 合计仅新增 1 次模型请求'
        : `首问跨端点合计新增 ${q1DeltaAcrossBothProviders} 次模型请求（期望 1）`);

    // 侧聊第 2 问
    const sideQ2Text = `侧聊第二问-${runId}`;
    const q2Res = await api.callSideChat('send', {
      parentSessionId: parent.sessionId,
      sideSessionId,
      workspaceId,
      requestId: randomUUID(),
      content: [{ type: 'text', text: sideQ2Text }],
      model: { provider: 'fake-b', model: MODEL_ID },
    });
    requireSetup(q2Res.ok === true, `侧聊 send Q2 失败：${JSON.stringify(q2Res)}`);
    await waitForTurn(api, sideSessionId, () => turnRequest(fakeB.requests, sideQ2Text) !== undefined);
    const sideBody2 = turnRequest(fakeB.requests, sideQ2Text);
    record(2, sideBody2?.reasoning_effort === 'high', `恢复提供方默认后请求的思考强度为 ${sideBody2?.reasoning_effort ?? '缺省'}`);

    // ── P0′-5：观测 S2 origin:'side' 与工作区过滤边界，并测试孤儿恢复与越权拒绝 ──
    const sideListRow = await rowOf(api, sideSessionId);
    record(1, Boolean(parentRow.cwd) && sideListRow?.cwd === parentRow.cwd,
      `首问创建侧聊的工作目录与主会话一致：${sideListRow?.cwd}`);
    const searchRes = await api.callSafe('session/search', { request: { query: sideQuoteMarker } });
    observations.s2Visibility = {
      listRow: sideListRow ?? null,
      searchResult: searchRes,
      workspaceFilteredByOriginSide: sideListRow?.origin === 'side',
      acpVisibilityNote: 'dsh-acp 仅按 origin==="subagent" 过滤，origin==="side" 会话在 ACP 恢复出口仍可见（带临时标题）',
    };
    record(5,
      sideListRow !== undefined &&
      sideListRow.origin === 'side' &&
      sideListRow.parentSessionId === parent.sessionId &&
      sideListRow.projections?.values?.agentPreset === SIDE_CHAT_PRESET_ID,
      `S2 属性核实：origin=${sideListRow?.origin ?? 'none'} parentSessionId=${sideListRow?.parentSessionId ?? 'none'} preset=${sideListRow?.projections?.values?.agentPreset ?? 'none'}`);
    if (!searchRes.ok) {
      record(5, false, `会话搜索失败：${searchRes.error.code}: ${searchRes.error.message}`);
    } else if (searchRes.value.available === false) {
      record(5, true, '当前 profile 未启用搜索，搜索可见性未验证');
    } else {
      const { items, complete } = searchRes.value;
      const sideVisible = items.some((item) => item.sessionId === sideSessionId);
      record(5, complete !== false && !sideVisible,
        `会话搜索命中数=${items.length}（含侧聊=${sideVisible}，搜索完成=${complete ?? '未提供'}）`);
    }

    // 登记表丢失时的 S2 孤儿侧聊恢复 + 父会话越权转正拒绝
    const clearedBeforePromote = await api.callSideChat('registry', { action: 'clear' });
    requireSetup(clearedBeforePromote.ok === true, '清空登记表失败');
    const orphanRecovered = await api.callSideChat('getForParent', { parentSessionId: parent.sessionId });
    requireSetup(orphanRecovered.ok === true && orphanRecovered.value?.active?.sideSessionId === sideSessionId,
      `登记表清空后未按 S2 origin/parentSession 恢复孤儿侧聊：${JSON.stringify(orphanRecovered)}`);
    const presetOnly = await api.call('session/create', {
      request: { workspaceId, agentPreset: SIDE_CHAT_PRESET_ID },
    });
    const denyPromotePresetOnly = await api.callSideChat('promote', {
      sideSessionId: presetOnly.sessionId,
      title: '越权',
    });
    record(4,
      denyPromotePresetOnly.ok === false && denyPromotePresetOnly.error?.code === 'side-chat/not-side-chat',
      denyPromotePresetOnly.ok === false
        ? `preset-only 普通会话转正被拒绝：${denyPromotePresetOnly.error?.code}`
        : 'preset-only 普通会话未被拒绝');

    const denyPromoteParent = await api.callSideChat('promote', { sideSessionId: parent.sessionId, title: '越权' });
    requireSetup(denyPromoteParent.ok === false && denyPromoteParent.error?.code === 'side-chat/not-side-chat',
      `父会话越权 promote 未被拒绝：${JSON.stringify(denyPromoteParent)}`);

    // ── P0′-4：原生 fork 转正、模型延续、归档、零记忆写入与幂等 ──
    const nextModel = await api.callSideChat('selectModel', {
      sessionId: sideSessionId, provider: 'fake-a', model: MODEL_ID, reasoningEffort: 'max',
    });
    requireSetup(nextModel.ok === true, `侧聊最后一次选模失败：${JSON.stringify(nextModel)}`);
    const reqCountBeforePromote = fakeA.requests.length + fakeB.requests.length;
    const memCountBeforePromote = memoryBridge.requests.length;
    const promoted = await api.callSideChat('promote', {
      sideSessionId,
      title: '转正后的正式会话',
    });
    const reqCountAfterPromote = fakeA.requests.length + fakeB.requests.length;
    const memCountAfterPromote = memoryBridge.requests.length;
    record(3, reqCountAfterPromote === reqCountBeforePromote && memCountAfterPromote === memCountBeforePromote,
      `转正过程新增模型请求数=${reqCountAfterPromote - reqCountBeforePromote}、记忆桥请求数=${memCountAfterPromote - memCountBeforePromote}（均要求为 0）`);

    requireSetup(promoted.ok === true, `promote 失败：${JSON.stringify(promoted)}`);
    const formalId = promoted.value.formalSessionId;
    record(4, typeof formalId === 'string' && formalId !== sideSessionId && promoted.value.reused === false,
      `fork 生成新正式会话 ID=${formalId}（源侧聊=${sideSessionId}），reused=${promoted.value.reused}`);

    const formalEvents = await api.call('session/events', {
      request: { address: { kind: 'session', sessionId: formalId } },
    });
    const formalEventsJson = JSON.stringify(formalEvents);
    const rawEvents = (formalEvents?.records ?? formalEvents?.events ?? formalEvents?.items ?? [])
      .map((entry) => entry?.event ?? entry);
    const turnEndCount = rawEvents.filter((event) => event?.type === 'turn/end').length;
    const hasFakeBHeader = rawEvents.some((event) => {
      if (event?.type !== 'request/header') return false;
      const cfg = event?.data?.header?.config ?? event?.data?.config;
      return cfg?.provider === 'fake-b' && cfg?.model === MODEL_ID;
    });
    record(4,
      formalEventsJson.includes(sideQuoteMarker) && formalEventsJson.includes(sideQ2Text) && turnEndCount >= 2 && hasFakeBHeader,
      `正式会话事件保留首问引用=${formalEventsJson.includes(sideQuoteMarker)}、第二问=${formalEventsJson.includes(sideQ2Text)}、turn/end 数=${turnEndCount}、fake-b request/header=${hasFakeBHeader}`);

    const formalRow = await rowOf(api, formalId);
    observations.formalSessionRow = formalRow ?? null;
    record(4,
      formalRow !== undefined &&
      formalRow.origin === undefined &&
      formalRow.projections?.values?.agentPreset === SIDE_CHAT_PRESET_ID,
      `正式会话在列表可见，origin=${formalRow?.origin ?? 'none'} agentPreset=${formalRow?.projections?.values?.agentPreset ?? 'unknown'}`);

    const regAfterPromote = await api.callSideChat('registry', { action: 'list' });
    const sideArchived = Boolean(regAfterPromote.value?.archivedSessionIds?.includes(sideSessionId));
    const parentNotArchived = !regAfterPromote.value?.archivedSessionIds?.includes(parent.sessionId);
    record(4, sideArchived && parentNotArchived,
      `源侧聊已归档=${sideArchived}，父会话未受影响=${parentNotArchived}`);

    // 已转正的正式 ID 绝不能再次作为侧聊目标转正
    const denyFormalAsSource = await api.callSideChat('promote', { sideSessionId: formalId, title: '二次越权' });
    requireSetup(denyFormalAsSource.ok === false && denyFormalAsSource.error?.code === 'side-chat/already-formal',
      `正式会话充当侧聊 promote 未被拒绝：${JSON.stringify(denyFormalAsSource)}`);

    // 最近两轮由 fake-b 回复，最后一次未发问的选择应路由到 fake-a。
    const formalQ3Text = `转正后第三问-${runId}`;
    const fakeBCountBeforeQ3 = fakeB.requests.length;
    await api.call('session/prompt', {
      request: {
        requestId: randomUUID(),
        sessionId: formalId,
        mode: 'queue',
        content: [{ type: 'text', text: formalQ3Text }],
      },
    });
    await waitForTurn(api, formalId,
      () => turnRequest(fakeB.requests, formalQ3Text) !== undefined
        || turnRequest(fakeA.requests, formalQ3Text) !== undefined);
    const formalQ3OnA = turnRequest(fakeA.requests, formalQ3Text) !== undefined
      && fakeB.requests.length === fakeBCountBeforeQ3;
    record(4, formalQ3OnA, `转正后继承最后一次未发问的 fake-a 选择=${formalQ3OnA}`);
    record(4, turnRequest(fakeA.requests, formalQ3Text)?.reasoning_effort === 'max', '转正后的首问沿用 max 思考强度');

    // 重复 promote 不得写回过期标题或清空另一窗口的新草稿。
    const manualTitle = '用户修改后的正式标题';
    const newDraft = '新侧聊草稿';
    await api.call('session/rename', { request: { sessionId: formalId, title: manualTitle } });
    await api.callSideChat('saveDraft', { parentSessionId: parent.sessionId, draft: newDraft });
    const promotedAgain = await api.callSideChat('promote', {
      sideSessionId,
      title: '转正后的正式会话',
    });
    record(4, promotedAgain.ok === true && promotedAgain.value?.formalSessionId === formalId && promotedAgain.value?.reused === true,
      `重复 promote 返回 formalSessionId=${promotedAgain.value?.formalSessionId} reused=${promotedAgain.value?.reused}`);
    const retainedTitle = (await rowOf(api, formalId))?.projections?.values?.title === manualTitle;
    const retainedDraft = (await api.callSideChat('getForParent', { parentSessionId: parent.sessionId })).value?.parentState?.draft === newDraft;
    record(4, retainedTitle && retainedDraft, `重试保留用户修改的正式标题=${retainedTitle}、新侧聊草稿=${retainedDraft}`);

    // 清空登记表模拟丢失后，再次 promote 仍按严格前缀回查出同一个 formalId
    const cleared = await api.callSideChat('registry', { action: 'clear' });
    requireSetup(cleared.ok === true, `清空登记表失败：${JSON.stringify(cleared)}`);
    const promotedRecovered = await api.callSideChat('promote', {
      sideSessionId,
      title: '转正后的正式会话',
    });
    record(4, promotedRecovered.ok === true && promotedRecovered.value?.formalSessionId === formalId && promotedRecovered.value?.reused === true,
      `登记表丢失后恢复 promote 返回 formalSessionId=${promotedRecovered.value?.formalSessionId} reused=${promotedRecovered.value?.reused}`);

    const askParent = async (text) => {
      await api.call('session/prompt', {
        request: { sessionId: parent.sessionId, requestId: randomUUID(), mode: 'queue', content: [{ type: 'text', text }] },
      });
      await waitForTurn(api, parent.sessionId, () => Boolean(turnRequest(fakeA.requests, text)));
    };
    const middle = `创建侧聊前的第二轮-${runId}`;
    const later = `创建侧聊后新增的主会话-${runId}`;
    await askParent(middle);
    const contextThread = { parentSessionId: parent.sessionId, threadId: randomUUID() };
    const frozen = await api.callSideChat('getForParent', { ...contextThread, includeParentContext: true });
    requireSetup(frozen.ok && frozen.value?.parentState?.parentContext?.turns.length === 2,
      `全历史侧聊冻结失败：${JSON.stringify(frozen)}`);
    const requestCountBeforePermission = fakeA.requests.length + fakeB.requests.length;
    const prepared = await api.callSideChat('getForParent', { ...contextThread, workspaceId, preparePermissions: true });
    requireSetup(prepared.ok && prepared.value.active?.sideSessionId, `侧聊权限初始化失败：${JSON.stringify(prepared)}`);
    const preparedSideId = prepared.value.active.sideSessionId;
    const preparedAgain = await api.callSideChat('getForParent', { ...contextThread, workspaceId, preparePermissions: true });
    const preparedRow = await rowOf(api, preparedSideId);
    record(1, preparedRow?.cwd === parentRow.cwd, `权限预创建的侧聊沿用主会话工作目录：${preparedRow?.cwd}`);
    record(1, preparedAgain.value?.active?.sideSessionId === preparedSideId && preparedRow?.blank === true
      && fakeA.requests.length + fakeB.requests.length === requestCountBeforePermission,
    '首问前打开权限会复用同一原生侧聊，无模型请求');
    await askParent(later);

    const askWithContext = async (client, addr, text, sessionId) => {
      const sent = await client.callSideChat('send', {
        ...addr, workspaceId, ...(sessionId ? { sideSessionId: sessionId } : {}),
        requestId: randomUUID(), model: sideModel, title: text, content: [{ type: 'text', text }],
      });
      requireSetup(sent.ok, `独立上下文发送失败：${JSON.stringify(sent)}`);
      await waitForTurn(client, sent.value.sideSessionId, () => Boolean(turnRequest(fakeB.requests, text)));
      return sent.value.sideSessionId;
    };
    const firstWithContext = `独立上下文首问-${runId}`;
    const contextSideId = await askWithContext(api, contextThread, firstWithContext, preparedSideId);
    const followupWithContext = `独立上下文追问-${runId}`;
    await askWithContext(api, contextThread, followupWithContext, contextSideId);
    await kernel.stop();
    kernel = await startKernel({ kernelDir, home, workspace, port: await freePort(), bridge: memoryBridge });
    const contextApi = await connect(kernel.url, () => kernel?.output?.() ?? '');
    const coldWithContext = `独立上下文重启续问-${runId}`;
    await askWithContext(contextApi, contextThread, coldWithContext, contextSideId);

    for (const question of [firstWithContext, followupWithContext, coldWithContext]) {
      const sent = turnRequest(fakeB.requests, question);
      const messages = sent?.messages ?? [];
      const content = JSON.stringify(messages);
      const pureQuestion = messages.some(({ role, content: message }) => role === 'user'
        && (Array.isArray(message) ? message.map((part) => part.text).join('') : message) === question);
      record(1, pureQuestion && content.split(parentMarker).length === 2 && content.includes(middle)
        && ![later, projectMarker, memoryMarker, ponytailMarker].some((marker) => content.includes(marker))
        && hasOnlySideTools(sent), `${question}保留两个主会话轮次且只出现一次，问题原文独立，未同步后续主会话或其他上下文`);
    }

    const selectionThread = { parentSessionId: parent.sessionId, threadId: randomUUID() };
    await contextApi.callSideChat('saveDraft', {
      ...selectionThread, dropParentContext: true, quotes: [{ id: 'selection', text: sideQuoteMarker }],
    });
    const selectedContext = await contextApi.callSideChat('getForParent', { ...selectionThread, includeParentContext: true });
    record(1, selectedContext.ok && selectedContext.value.parentState.parentContext === null,
      '选区侧聊保持自动继承关闭，水合不重新读取主会话');

    const promotedContext = await contextApi.callSideChat('promote', { sideSessionId: contextSideId, title: '独立上下文转正' });
    requireSetup(promotedContext.ok, `有主会话上下文的侧聊转正失败：${JSON.stringify(promotedContext)}`);
    await kernel.stop();
    await writeFile(join(home, 'profiles', PROFILE, 'cordis.patch.yml'), buildProfilePatch({
      portA: fakeA.port,
      portB: fakeB.port,
      pluginEntries: pluginEntries.filter(({ id }) => id !== 'xlink-side-chat'),
    }), 'utf8');
    kernel = await startKernel({ kernelDir, home, workspace, port: await freePort(), bridge: memoryBridge });
    const disabledApi = await connect(kernel.url, () => kernel?.output?.() ?? '');
    const resumedText = `停用侧聊后续聊-${runId}`;
    const resumed = await disabledApi.callSafe('session/prompt', {
      request: { sessionId: formalId, requestId: randomUUID(), mode: 'queue', content: [{ type: 'text', text: resumedText }] },
    });
    if (resumed.ok) await waitForTurn(disabledApi, formalId, () => turnRequest(fakeA.requests, resumedText) !== undefined);
    const resumedRequest = turnRequest(fakeA.requests, resumedText);
    record(4, resumed.ok && resumedRequest?.reasoning_effort === 'max' && !hasToolDefinitions(resumedRequest),
      resumed.ok ? `停用侧聊并重启后正式会话可续聊，tools=${toolCountOf(resumedRequest)}，思考强度=${resumedRequest?.reasoning_effort}` : `停用后续聊失败：${resumed.error?.message}`);

    const contextFormalId = promotedContext.value.formalSessionId;
    const formalContextQuestion = `转正并停用侧聊后保留上下文-${runId}`;
    await disabledApi.call('session/prompt', {
      request: { sessionId: contextFormalId, requestId: randomUUID(), mode: 'queue', content: [{ type: 'text', text: formalContextQuestion }] },
    });
    await waitForTurn(disabledApi, contextFormalId, () => Boolean(turnRequest(fakeB.requests, formalContextQuestion)));
    const restoredContext = turnRequest(fakeB.requests, formalContextQuestion);
    record(4, JSON.stringify(restoredContext?.messages).split(parentMarker).length === 2 && !hasToolDefinitions(restoredContext),
      '转正后的原生记录在停用侧聊入口后仍可恢复一次主会话上下文');

    // ── P0′-6：对已安装内核目录做全量树快照比对 ──
    const kernelSnapshotAfter = await snapshotDirectory(kernelDir);
    const kernelUntouched =
      kernelSnapshotBefore.length === kernelSnapshotAfter.length &&
      kernelSnapshotBefore.every((entry, idx) => entry === kernelSnapshotAfter[idx]);
    record(6, kernelUntouched,
      kernelUntouched
        ? `已安装内核目录全量快照一致（共 ${kernelSnapshotAfter.length} 个文件，零增删改）`
        : `已安装内核目录全量快照发生变化（before=${kernelSnapshotBefore.length}, after=${kernelSnapshotAfter.length}）`);
  } finally {
    await kernel?.stop().catch(() => {});
    await fakeA.close();
    await fakeB.close();
    await memoryBridge.close();
    if (keep) console.log(`临时目录保留：${root}`);
    else await rm(root, { recursive: true, force: true });
  }

  const verdict = evaluate(findings);
  const lines = [`侧聊 P0′ 探针 · 内核 ${kernelDir}`, ''];
  for (const [item, title] of Object.entries(P0_ITEMS)) {
    const entry = verdict.items.find((candidate) => String(candidate.item) === item);
    lines.push(`  ${title}：${entry?.ok === true ? '通过' : '未通过'}`);
    for (const check of entry?.checks ?? []) lines.push(`    ${check.ok ? '✓' : '✗'} ${check.detail}`);
  }
  lines.push('', verdict.ok ? '结论：P0′ 通过。' : '结论：P0′ 未通过，按 design.md §4 不开始发布实现。');
  console.log(lines.join('\n'));
  if (reportPath !== undefined) {
    // 报告保留两个假端点收到的实际请求体与记忆桥记录：设计 §4 要求记录真实请求，而不只是结论。
    const evidence = {
      requests: { 'fake-a': fakeA.requests, 'fake-b': fakeB.requests },
      memoryBridge: { contextRequests: memoryBridge.contextRequests, totalRequests: memoryBridge.requests.length },
      observations,
    };
    await writeFile(reportPath, `${JSON.stringify({ kernel: kernelDir, verdict, findings, evidence }, null, 2)}\n`);
  }
  process.exitCode = verdict.ok ? 0 : 2;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    const cause = error?.cause ? `\nCause: ${error.cause?.stack ?? error.cause}` : '';
    console.error(`侧聊 P0′ 探针失败：${error?.stack ?? error}${cause}`);
    process.exitCode = 1;
  });
}
