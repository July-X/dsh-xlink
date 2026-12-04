import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { appendFileSync, copyFileSync, mkdirSync, realpathSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const script = fileURLToPath(import.meta.url);
const query = 'GEMINI-NTFS-SEARCH';
const title = 'Run mcp_xlink-dsh_search_workspace';
export const searchCases = {
  allow: { directory: 'docs', query },
  reject: { directory: 'docs', query },
  budget: { directory: 'many', query },
};

export function seedSearchFixture(runRoot, project) {
  mkdirSync(join(project, 'docs'), { recursive: true });
  mkdirSync(join(project, 'alternate'));
  mkdirSync(join(project, 'many'));
  writeFileSync(join(project, 'docs', 'canary.txt'), 'unrelated\n' + query + ' exact fixture match\n');
  writeFileSync(join(project, 'alternate', 'replacement.txt'), query + ' different directory\n');
  writeFileSync(join(project, 'many', 'long.txt'), Array.from({ length: 16 }, (_, i) =>
    (i + 1) + ' ' + query + ' 窗' + 'z'.repeat(170)).join('\n'));
  const cli = join(runRoot, 'gemini-acp.cmd');
  const entry = join(runRoot, 'gemini-acp.mjs');
  const auditPath = join(runRoot, 'gemini-acp.jsonl');
  copyFileSync(script, entry);
  const quote = path => '"' + path.replaceAll('%', '%%') + '"';
  writeFileSync(cli, '@echo off\r\n' + [process.execPath, entry, auditPath].map(quote).join(' ') + ' %*\r\n');
  return { cli, auditPath };
}

export async function finishSearchChild(child, closed) {
  const wait = () => Promise.race([closed, delay(1500, null, { ref: false })]);
  child.stdin.end();
  let result = await wait();
  const forced = result === null;
  if (forced) {
    child.kill();
    result = await wait();
  }
  assert.ok(result, 'The owned search MCP process did not close');
  return { pid: child.pid, ...result, forced };
}

async function callSearch(server, name) {
  assert.equal(server.name, 'xlink-dsh');
  assert.equal(realpathSync(server.command), realpathSync(process.env.DSH_E2E_APP_BINARY));
  assert.equal(server.args[0], '--xlink-acp-goal-stdio');
  const child = spawn(server.command, server.args, { windowsHide: true, stdio: ['pipe', 'pipe', 'ignore'] });
  const closed = new Promise(resolve => child.once('close', (code, signal) => resolve({ code, signal })));
  const lines = createInterface({ input: child.stdout });
  let nextId = 0;
  let exact, mcp;
  let failed = false;
  const deniedVariants = [];
  try {
    const ask = (method, params) => new Promise((resolve, reject) => {
      const id = ++nextId;
      const finish = (error, value) => {
        clearTimeout(timer);
        lines.off('line', onLine);
        child.off('error', finish);
        error ? reject(error) : resolve(value);
      };
        const onLine = line => {
          try {
            const frame = JSON.parse(line);
            if (frame.id === id) finish(frame.error, frame.result);
          } catch (error) {
            finish(error);
          }
        };
      const timer = setTimeout(() => finish(new Error('MCP request timed out: ' + method)), 10_000);
      lines.on('line', onLine);
      child.once('error', finish);
      child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
    });
    await ask('initialize', { protocolVersion: '2025-11-25' });
    assert.deepEqual((await ask('tools/list', {})).tools.map(tool => tool.name), ['search_workspace']);
    const call = args => ask('tools/call', { name: 'search_workspace', arguments: args });
    const args = searchCases[name];
    if (name === 'allow') {
      for (const altered of [{ ...args, query: 'unrelated' }, { ...args, directory: 'alternate' }]) {
        const bypass = await call(altered);
        assert.doesNotMatch(JSON.stringify(bypass.content), /fixture match|unrelated|different directory/u);
        deniedVariants.push(bypass.isError);
      }
    }
    exact = await call(args);
  } catch (error) {
    failed = true;
    throw error;
  } finally {
    lines.close();
    try {
      mcp = await finishSearchChild(child, closed);
    } catch (error) {
      if (!failed) throw error;
      console.error('Search MCP cleanup also failed:', error.message);
    }
  }
  return { exact, deniedVariants, mcp };
}

function serve(auditPath) {
  const sessionId = 'gemini-search-e2e';
  const audit = row => appendFileSync(auditPath, JSON.stringify(row) + '\n');
  const send = message => console.log(JSON.stringify({ jsonrpc: '2.0', ...message }));
  const reply = (id, result) => send({ id, result });
  const update = body => send({ method: 'session/update', params: { sessionId, update: body } });
  const say = text => update({ sessionUpdate: 'agent_message_chunk', content: { type: 'text', text } });
  const configOptions = [{ id: 'model', category: 'model', type: 'select', currentValue: 'fixture-model',
    options: [{ value: 'fixture-model', name: 'Synthetic Gemini Search' }] }];
  let server, pending, nextRequest = 200;
  async function handle(frame) {
    switch (frame.method) {
      case 'initialize':
        return reply(frame.id, { protocolVersion: 1, authMethods: [],
          agentInfo: { name: 'synthetic-gemini-search', version: '0.0.0' },
          agentCapabilities: { loadSession: true, sessionCapabilities: { resume: {}, close: {} } } });
      case 'session/new':
      case 'session/load':
      case 'session/resume':
        [server] = frame.params.mcpServers;
        return reply(frame.id, { sessionId, configOptions });
      case 'session/set_config_option':
        return reply(frame.id, { configOptions });
      case 'session/close':
        return reply(frame.id, {});
      case 'session/prompt': {
        const text = frame.params.prompt.map(part => part.text ?? '').join('\n');
        const name = text.match(/Gemini search (ready|allow|reject|budget)\b/u)?.[1];
        if (name === 'ready') {
          say('Synthetic Gemini search session ready');
          reply(frame.id, { stopReason: 'end_turn' });
          return audit({ case: name });
        }
        assert.ok(searchCases[name], 'Unexpected synthetic prompt');
        const callId = 'gemini-search-' + name;
        pending = { name, id: ++nextRequest, promptId: frame.id, callId };
        return send({ id: pending.id, method: 'session/request_permission', params: {
          sessionId, toolCall: { toolCallId: callId, title, kind: 'other',
            rawInput: { ...searchCases[name], toolSummary: 'Search only the shown synthetic directory and literal' } },
          options: [{ optionId: 'allow', kind: 'allow_once', name: '允许一次' },
            { optionId: 'reject', kind: 'reject_once', name: '拒绝' }],
        } });
      }
    }
    if (!pending || pending.id !== frame.id) return;
    const { name, promptId, callId } = pending;
    pending = undefined;
    const decision = frame.result?.outcome?.optionId;
    assert.equal(decision, name === 'reject' ? 'reject' : 'allow');
    const { exact, deniedVariants, mcp } = await callSearch(server, name);
    update({ sessionUpdate: 'tool_call', toolCallId: callId, title, kind: 'other', status: 'in_progress' });
    update({ sessionUpdate: 'tool_call_update', toolCallId: callId, status: exact.isError ? 'failed' : 'completed',
      content: exact.content.map(content => ({ type: 'content', content })) });
    say('Synthetic Gemini search finished: ' + name);
    reply(promptId, { stopReason: 'end_turn' });
    audit({ case: name, decision, deniedVariants, exact, mcp });
  }
  createInterface({ input: process.stdin }).on('line', line => {
    const frame = JSON.parse(line);
    handle(frame).catch(error => {
      audit({ case: pending?.name, error: String(error) });
      if (frame.method) send({ id: frame.id, error: { code: -32603, message: String(error) } });
    });
  });
}

if (process.argv[1] && resolve(process.argv[1]) === script) {
  const [auditPath, ...flags] = process.argv.slice(2);
  if (flags.includes('--version')) console.log('synthetic-gemini-search 0.0.0');
  else serve(auditPath);
}
