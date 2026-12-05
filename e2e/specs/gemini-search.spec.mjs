import assert from 'node:assert/strict';
import { execFile, execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, symlinkSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { createConnection } from 'node:net';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { browser } from '@wdio/globals';
import { withExecuteOptions } from '@wdio/tauri-service';
import { inside } from '../launcher.mjs';
import { connect, parseLaunchUrl } from '../../scripts/side-chat-p0-probe.mjs';
import { seedSearchFixture, searchCases } from '../fixtures/gemini-search-acp.mjs';

const preset = 'xlink-antigravity-native';
const fixture = process.env.DSH_E2E_GEMINI_KERNEL;
const automation = fileURLToPath(new URL('../fixtures/gemini-workbench-uia.ps1', import.meta.url));
const run = promisify(execFile);

async function ipc(command, args = {}) {
  const response = await browser.executeAsync((command, args, done) => {
    const core = window.__TAURI__.core;
    if (command === 'start_kernel') args.onEvent = new core.Channel();
    core.invoke(command, args).then(result => done({ result }), error => done({ failure: String(error) }));
  }, command, args);
  assert.equal(response.failure, undefined, command);
  return response.result;
}

async function waitFor(action, message) {
  const deadline = Date.now() + 30_000;
  do {
    const result = await action();
    if (result) return result;
    await delay(250);
  } while (Date.now() < deadline);
  assert.fail(message);
}

async function workbenchUrl(home) {
  const logs = join(home, 'shell', 'dev', 'logs');
  return waitFor(() => {
    const log = readdirSync(logs).filter(file => file.includes('default-dev-kernel-')).sort().at(-1);
    if (!log) return false;
    const latest = parseLaunchUrl(readFileSync(join(logs, log), 'utf8').split('\n').reverse().join('\n'));
    if (!latest) return false;
    const url = new URL(latest);
    assert.equal(url.protocol, 'http:');
    assert.equal(url.hostname, '127.0.0.1');
    assert.equal(url.port, process.env.DSH_E2E_EXPECTED_PORT);
    return url;
  }, '等待隔离工作台地址');
}

async function workbench(action, name, binary = process.env.DSH_E2E_APP_BINARY) {
  const args = ['-NoProfile', '-NonInteractive', '-File', automation, '-Binary', binary,
    '-Action', action, '-Name', name];
  try {
    const { stdout } = await run('powershell.exe', args, { timeout: 20_000, windowsHide: true });
    return JSON.parse(stdout.trim());
  } catch (error) {
    throw new Error('Windows UI Automation ' + action + ' ' + name + ' (' +
      (error.killed ? '超时' : error.code) + '): ' + (error.stderr || error.message), { cause: error });
  }
}

function workbenchListening() {
  return new Promise((resolve, reject) => {
    const socket = createConnection({ host: '127.0.0.1', port: Number(process.env.DSH_E2E_EXPECTED_PORT) });
    socket.setTimeout(1000, () => socket.destroy(new Error('隔离工作台端口探测超时')));
    socket.once('connect', () => { socket.destroy(); resolve(true); });
    socket.once('error', error => error.code === 'ECONNREFUSED' ? resolve(false) : reject(error));
  });
}

async function stopWorkbench(opened, click = name => workbench('click', name)) {
  if (opened) {
    try {
      await waitFor(() => click('概览'), '返回隔离管理面板');
      await waitFor(() => click('工作台'), '打开隔离工作台状态');
      await waitFor(() => click('停止工作台'), '停止隔离工作台');
      await waitFor(async () => !await workbenchListening(), '确认界面已停止隔离工作台');
      return 'uia';
    } catch (error) {
      console.warn('UIA 停止失败，尝试主窗口 stop_kernel', error.message);
    }
  }
  // The main webview remains addressable by label when the harness hides it.
  await browser.tauri.execute('return window.__TAURI__.core.invoke("stop_kernel");',
    withExecuteOptions({ windowLabel: 'main' }));
  await waitFor(async () => !await workbenchListening(), '确认 stop_kernel 已释放隔离端口');
  return 'ipc';
}

async function withWorkbenchCleanup(body, cleanup) {
  let failed = false;
  try {
    return await body();
  } catch (error) {
    failed = true;
    throw error;
  } finally {
    try {
      await cleanup();
    } catch (error) {
      if (!failed) throw error;
      console.error('工作台收尾也失败', error.message);
    }
  }
}

describe('Gemini Windows 工作区搜索', function () {
  (process.platform === 'win32' && fixture ? it : it.skip)('工作台逐次审批、查询和目录绑定、截断及会话结果', async function () {
    this.timeout(300_000);
    await browser.setTimeout({ script: 125_000 });
    const runRoot = process.env.DSH_E2E_RUN_ROOT;
    const home = process.env.DSH_E2E_EXPECTED_HOME;
    const kernel = realpathSync(fixture);
    assert.ok(inside(dirname(dirname(runRoot)), kernel), 'DSH 测试副本须位于隔离任务目录');
    const version = JSON.parse(readFileSync(join(kernel, 'node_modules/@deepseek-ai/dsh/package.json'), 'utf8')).version;
    assert.match(version, /^\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?$/);
    const install = join(home, 'kernels', 'dsh', 'versions', version);
    mkdirSync(dirname(install), { recursive: true });
    symlinkSync(kernel, install, 'junction');
    assert.equal(realpathSync(install), kernel);
    const disk = await ipc('disk_usage');
    const dataDir = dirname(disk.report.unreadable.find(path => path.endsWith('kernels')));
    writeFileSync(join(dataDir, 'active.txt'), version + '\n');

    const project = join(runRoot, 'gemini-search-workspace');
    const { cli, auditPath } = seedSearchFixture(runRoot, project);
    execFileSync('git', ['init', '--quiet', '--template='], {
      cwd: project, env: { ...process.env, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: join(runRoot, 'gitconfig') },
    });
    const approvedProjects = [realpathSync(project), '\\\\?\\' + realpathSync(project)];
    const acpConfig = join(home, 'shell', 'dev', 'acp', 'config.json');
    mkdirSync(dirname(acpConfig), { recursive: true });
    assert.ok(!existsSync(acpConfig), '需要一个全新的隔离 ACP 配置');
    writeFileSync(acpConfig, JSON.stringify({ schemaVersion: 1, approvedProjects }));
    assert.equal((await ipc('acp_set_cli_path', { path: cli })).cliPath, cli);
    const saved = await ipc('acp_save_preset', {
      preferences: { role: '', recallMemory: false, goalTool: false, workspaceRead: false, workspaceSearch: true },
    });
    assert.equal(saved.workspaceSearch, true);
    // 新装默认关闭；保存配置不再顺带启用，必须单独拨开才会接线。
    assert.equal((await ipc('acp_set_preset_enabled', { enabled: true })).enabled, true);

    const earlyError = new Error('synthetic failure before harness becomes reachable');
    let earlyStop;
    await assert.rejects(withWorkbenchCleanup(async () => {
      assert.equal((await ipc('start_kernel')).running, true);
      assert.equal(await workbenchListening(), true);
      throw earlyError;
    }, async () => {
      earlyStop = await stopWorkbench(true, name => workbench('click', name, join(runRoot, 'missing-uia-fixture.exe')));
    }), error => error === earlyError);
    assert.equal(earlyStop, 'ipc');
    writeFileSync(join(process.env.DSH_E2E_EVIDENCE_DIR, 'gemini-search-cleanup-failure.json'),
      JSON.stringify({ originalError: earlyError.message, stop: earlyStop, portReleased: !await workbenchListening() }, null, 2) + '\n');

    let openedWorkbench = false;
    let updates, sessionId;
    await withWorkbenchCleanup(async () => {
      assert.equal((await ipc('start_kernel')).running, true);
      await waitFor(async () => (await ipc('acp_get_preset')).applyState === 'applied', '等待搜索配置生效');
      const url = await workbenchUrl(home);
      const api = await connect(url.href, () => 'isolated Gemini search workbench');
      const { workspace: { workspaceId } } = await api.call('workspace/create', { request: { path: project } });
      ({ sessionId } = await api.call('session/create', { request: { workspaceId, agentPreset: preset } }));
      const discovered = await api.postJson('/api/xlink-antigravity-mode', JSON.stringify({ sessionId, action: 'discover' }));
      assert.equal(discovered.status, 200, '假 ACP 模型发现');
      await api.call('session/selectModel', { request: { sessionId, provider: preset, model: 'fixture-model' } });
      const prompt = text => api.call('session/prompt', { request: { sessionId, mode: 'queue', requestId: randomUUID(),
        content: [{ type: 'text', text }] } });

      await prompt('Gemini search ready');
      await waitFor(() => readAudit().some(row => row.case === 'ready' || row.error), '等待假 ACP 首轮');
      assert.ok(readAudit().some(row => row.case === 'ready'), JSON.stringify(readAudit()));
      // The embedded driver cannot address the harness child that owns approval IPC.
      // Use Windows UI Automation inside the isolated application process after launch.
      openedWorkbench = true;
      await browser.execute(() => setTimeout(() => window.__TAURI__.core.invoke('open_harness'), 100));
      await waitFor(async () => {
        await workbench('click', '继续');
        return workbench('find', 'gemini-search-workspace');
      }, '等待真实工作台展示合成工作区');
      await waitFor(() => workbench('expand', 'gemini-search-workspace'), '展开合成工作区');
      await waitFor(() => workbench('select', 'Gemini search ready'), '打开合成 Gemini 会话');

      for (const [name, search] of Object.entries(searchCases)) {
        await prompt('Gemini search ' + name);
        await waitFor(async () => (await workbench('read', 'Antigravity 审批')).some(details =>
          details.includes(JSON.stringify(search.directory)) && details.includes(JSON.stringify(search.query))),
        '等待审批卡显示确切目录和查询：' + name);
        const choice = name === 'reject' ? '拒绝' : '允许一次';
        await waitFor(() => workbench('click', choice), '点击真实审批卡：' + choice);
        await waitFor(() => readAudit().some(row => (row.case === name && row.exact) || row.error),
          '等待 stdio MCP 结果：' + name);
        const failed = readAudit().find(row => row.error);
        assert.equal(failed, undefined, JSON.stringify(failed));
      }
      const rows = readAudit();
      const [allow, reject, budget] = Object.keys(searchCases).map(name => rows.find(row => row.case === name && row.exact));
      assert.deepEqual(allow.deniedVariants, [true, true]);
      assert.equal(reject.exact.isError, true);
      assert.doesNotMatch(JSON.stringify(reject.exact.content), /exact fixture match/);
      const result = row => JSON.parse(row.exact.content[0].text);
      assert.equal(allow.exact.isError, false);
      assert.deepEqual(result(allow), { directory: 'docs', truncated: false,
        matches: [{ file: 'canary.txt', line: 2, snippet: searchCases.allow.query + ' exact fixture match' }] });
      assert.equal(budget.exact.isError, false);
      assert.equal(result(budget).truncated, true);
      assert.equal(result(budget).matches.length, 12);
      assert.ok(result(budget).matches.every(item => [...item.snippet].length === 160));
      for (const row of [allow, reject, budget]) {
        assert.ok(row.mcp.pid > 0);
        assert.deepEqual({ code: row.mcp.code, signal: row.mcp.signal, forced: row.mcp.forced },
          { code: 0, signal: null, forced: false });
      }

      updates = await waitFor(async () => {
        const history = await api.call('session/events', { request: { address: { kind: 'session', sessionId } } });
        const tools = history.records.map(entry => entry.event ?? entry)
          .filter(entry => entry.type === 'plugin:antigravity/tool');
        const updates = tools.filter(entry => entry.data.phase === 'update');
        if (updates.length < 3) return false;
        assert.deepEqual(updates.map(entry => entry.data.status), ['completed', 'failed', 'completed']);
        for (const [index, row] of [allow, reject, budget].entries()) {
          const update = updates[index].data;
          assert.ok(tools.some(entry => entry.data.phase === 'start' && entry.data.callId === update.callId
            && entry.data.title === 'Run mcp_xlink-dsh_search_workspace'));
          assert.equal(update.result.text, row.exact.content[0].text);
        }
        return updates;
      }, '等待 DSH 会话记录工具结果');
    }, () => stopWorkbench(openedWorkbench));
    writeFileSync(join(process.env.DSH_E2E_EVIDENCE_DIR, 'gemini-search.json'),
      JSON.stringify({ sessionId, rows: readAudit(), updates, portReleased: !await workbenchListening() }, null, 2) + '\n');

    function readAudit() {
      return existsSync(auditPath) ? readFileSync(auditPath, 'utf8').trim().split('\n').filter(Boolean).map(JSON.parse) : [];
    }
  });
});
