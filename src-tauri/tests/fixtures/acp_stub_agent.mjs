// ACP v1 测试桩：模拟官方 agy acp 的公开协议行为，不接触网络与真实账号。
// 用法：node acp_stub_agent.mjs acp [bad-frame]
import process from 'node:process';
import readline from 'node:readline';

const args = process.argv.slice(2);
if (args[0] === '--version') {
  process.stdout.write('agy-stub 0.0.1\n');
  process.exit(0);
}
const mode = args[1] || 'normal';
const sessionId = 'stub-session-1';
let nextRequestId = 1000;
let pendingPrompt = null;
let permissionRequestId = null;
let splitNextUpdate = false;

function send(value) {
  const text = JSON.stringify(value);
  if (splitNextUpdate && value.method === 'session/update') {
    splitNextUpdate = false;
    const bytes = Buffer.from(text + '\r\n');
    const cut = Math.floor(bytes.length / 2);
    process.stdout.write(bytes.subarray(0, cut));
    // 同步写另一半：两帧之间不允许插队，否则对端会把半行与下一帧拼在一起。
    process.stdout.write(bytes.subarray(cut));
    return;
  }
  process.stdout.write(text + '\n');
}
function reply(id, result) { send({ jsonrpc: '2.0', id, result }); }
function fail(id, code, message) { send({ jsonrpc: '2.0', id, error: { code, message } }); }
function notify(method, params) { send({ jsonrpc: '2.0', method, params }); }
function update(payload) {
  send({ jsonrpc: '2.0', method: 'session/update', params: { sessionId, update: payload } });
}
function agentChunk(text) { update({ sessionUpdate: 'agent_message_chunk', content: { type: 'text', text } }); }
function userChunk(text) { update({ sessionUpdate: 'user_message_chunk', content: { type: 'text', text } }); }

const configOptions = [
  {
    id: 'model',
    name: '模型',
    type: 'select',
    currentValue: 'm1',
    options: [
      { value: 'm1', name: '模型一' },
      { value: 'm2', name: '模型二' },
    ],
  },
  {
    id: 'thinking',
    name: '思考强度',
    type: 'select',
    currentValue: 'high',
    options: [
      { value: 'high', name: '高' },
      { value: 'low', name: '低' },
    ],
  },
];

function handlePrompt(message) {
  const promptText = message.params.prompt.map((block) => block.text || '').join('');
  if (mode === 'background') {
    agentChunk('body before background completion');
    if (promptText === 'next') {
      reply(message.id, { stopReason: 'end_turn' });
      return;
    }
    update({ sessionUpdate: 'tool_call', toolCallId: 'task-1', status: 'in_progress' });
    if (promptText === 'daemon') reply(message.id, { stopReason: 'end_turn' });
    else pendingPrompt = { id: message.id };
    return;
  }
  pendingPrompt = { id: message.id };
  splitNextUpdate = true;
  agentChunk('分块');
  agentChunk('文本');
  const requestId = ++nextRequestId;
  permissionRequestId = requestId;
  send({
    jsonrpc: '2.0',
    id: requestId,
    method: 'session/request_permission',
    params: {
      sessionId,
      toolCall: {
        toolCallId: 'call-1',
        title: '写入 demo.txt',
        rawInput: { command: 'echo ' + promptText + ' > demo.txt' },
      },
      options: [
        { optionId: 'allow-1', name: '允许一次', kind: 'allow_once' },
        { optionId: 'reject-1', name: '拒绝', kind: 'reject_once' },
      ],
    },
  });
  send({
    jsonrpc: '2.0',
    id: ++nextRequestId,
    method: 'fs/read_text_file',
    params: { sessionId, path: '/etc/hosts' },
  });
}

function handlePermissionResponse(message) {
  if (!pendingPrompt) {
    return;
  }
  const outcome = message.result && message.result.outcome;
  if (outcome && outcome.outcome === 'selected' && outcome.optionId === 'allow-1') {
    update({
      sessionUpdate: 'tool_call',
      toolCallId: 'call-1',
      title: '写入 demo.txt',
      status: 'in_progress',
    });
    update({
      sessionUpdate: 'tool_call_update',
      toolCallId: 'call-1',
      status: 'completed',
    });
    const prompt = pendingPrompt;
    pendingPrompt = null;
    reply(prompt.id, { stopReason: 'end_turn' });
    return;
  }
  const prompt = pendingPrompt;
  pendingPrompt = null;
  reply(prompt.id, { stopReason: 'cancelled' });
}

const reader = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
reader.on('line', (line) => {
  if (!line.trim()) {
    return;
  }
  let message;
  try {
    message = JSON.parse(line);
  } catch {
    process.stdout.write('{"broken":true' + '\n');
    return;
  }
  if (message.method) {
    switch (message.method) {
      case 'initialize':
        if (mode === 'bad-frame') {
          setTimeout(() => process.stdout.write('{not json}\n'), 5);
        }
        reply(message.id, {
          protocolVersion: 1,
          agentCapabilities: {
            loadSession: true,
            sessionCapabilities: { resume: {}, close: {} },
          },
          agentInfo: { name: 'agy-stub', version: '0.0.1' },
        });
        break;
      case 'session/new':
        reply(message.id, { sessionId, configOptions });
        break;
      case 'session/prompt':
        handlePrompt(message);
        break;
      case 'session/load':
        userChunk('同样的问题');
        agentChunk('第一次回答');
        userChunk('同样的问题');
        agentChunk('第二次回答');
        reply(message.id, { configOptions });
        break;
      case 'session/resume':
        if (message.params.sessionId === 'missing-session') {
          fail(message.id, -32002, 'Session not found');
        } else if (message.params.sessionId === 'rejected-session') {
          fail(message.id, -32602, 'Cannot resume session in this workspace');
        } else if (mode === 'resume-hold') {
          notify('stub/resume-held', { sessionId: message.params.sessionId });
        } else {
          reply(message.id, { configOptions });
        }
        break;
      case 'session/set_config_option':
        reply(message.id, {
          configOptions: configOptions.map((option) => {
            if (option.id !== message.params.configId) {
              return option;
            }
            return Object.assign({}, option, { currentValue: message.params.value });
          }),
        });
        break;
      case 'session/close':
        reply(message.id, {});
        break;
      case 'session/cancel':
        if (pendingPrompt) {
          const prompt = pendingPrompt;
          pendingPrompt = null;
          reply(prompt.id, { stopReason: 'cancelled' });
        }
        break;
      case 'stub/finish_background':
        if (mode === 'background' && pendingPrompt) {
          update({ sessionUpdate: 'tool_call_update', toolCallId: 'task-1', status: 'completed' });
          reply(pendingPrompt.id, { stopReason: 'end_turn' });
          pendingPrompt = null;
        }
        break;
      default:
        fail(message.id, -32601, 'unknown method');
    }
    return;
  }
  if (message.id && message.method === 'session/request_permission') {
    handlePermissionResponse(message);
    return;
  }
  if (message.id === permissionRequestId) {
    permissionRequestId = null;
    handlePermissionResponse(message);
    return;
  }
  if (message.error) {
    notify('stub/fs-refused', { code: message.error.code });
  }
});
reader.on('close', () => process.exit(0));
