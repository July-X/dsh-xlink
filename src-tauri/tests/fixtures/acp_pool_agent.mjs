import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';

const sessions = new Map();
const input = createInterface({ input: process.stdin });
const send = frame => process.stdout.write(JSON.stringify({ jsonrpc: '2.0', ...frame }) + '\n');
const reply = (id, result) => send({ id, result });

input.on('line', line => {
  const { method, id, params } = JSON.parse(line);
  const sessionId = params?.sessionId;
  if (method === 'initialize') {
    reply(id, {
      protocolVersion: 1,
      agentInfo: { name: 'pool-stub', version: 'test' },
      agentCapabilities: { sessionCapabilities: { resume: {}, close: {} } },
    });
  } else if (method === 'session/resume') {
    setTimeout(() => {
      const worker = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], {
        stdio: ['ignore', 'inherit', 'inherit'],
      });
      sessions.set(sessionId, worker);
      reply(id, { sessionId, worker: worker.pid });
    }, 200);
  } else if (method === 'session/close') {
    if (!sessions.has(sessionId)) {
      send({ id, error: { code: -32603, message: 'close preceded resume' } });
      return;
    }
    sessions.get(sessionId).kill();
    sessions.delete(sessionId);
    reply(id, {});
  } else if (method === 'session/prompt') {
    send({ id: id + 1000, method: 'session/request_permission', params: { sessionId } });
  } else if (method === 'test/ping') {
    reply(id, { sessions: [...sessions.keys()] });
  } else if (method === 'test/exit') {
    process.exit(17);
  }
});
