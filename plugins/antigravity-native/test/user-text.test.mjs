import assert from 'node:assert/strict';
import test from 'node:test';
import { userText } from '../host/user-text.js';

function message(id, text, source = { kind: 'user', rpcId: 'r1' }) {
  return { id, content: [{ type: 'text', text }], source };
}

test('只取本轮真实用户文本，记忆等运行时上下文不进 CLI', () => {
  const memory = message('m1', '记忆内容', { kind: 'runtime-context' });
  assert.deepEqual(userText([message('u1', '你好'), memory]), { id: 'u1', text: '你好' });
  assert.equal(userText([memory]), undefined);
});

test('附件、多条用户消息和空文本不发送', () => {
  assert.equal(userText([{ id: 'u1', content: [{ type: 'image' }], source: { kind: 'user', rpcId: 'r' } }]), undefined);
  assert.equal(userText([message('u1', 'a'), message('u2', 'b')]), undefined);
  assert.equal(userText([message('u1', '   ')]), undefined);
});
