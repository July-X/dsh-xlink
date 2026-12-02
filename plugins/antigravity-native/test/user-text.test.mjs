import assert from 'node:assert/strict';
import test from 'node:test';
import { userText } from '../host/user-text.js';

function message(id, text, source = { kind: 'user', rpcId: 'r1' }) {
  return { id, content: [{ type: 'text', text }], source };
}

test('只取本轮真实用户文本，记忆等运行时上下文不进 CLI', () => {
  const memory = message('m1', '记忆内容', { kind: 'runtime-context' });
  assert.deepEqual(userText([message('u1', '你好'), memory]), { id: 'u1', text: '你好', images: [] });
  assert.equal(userText([memory]), undefined);
});

test('图片可单独发送；附件、多条用户消息和空文本不发送', () => {
  const imageOnly = userText([{ id: 'u1', content: [{ type: 'image', attachment: { attachmentId: 'a' } }], source: { kind: 'user', rpcId: 'r' } }]);
  assert.equal(imageOnly.id, 'u1');
  assert.equal(imageOnly.text, '');
  assert.equal(imageOnly.images.length, 1);
  const withImage = userText([{ id: 'u2', content: [{ type: 'text', text: '看图' }, { type: 'image', attachment: {} }], source: { kind: 'user', rpcId: 'r' } }]);
  assert.equal(withImage.text, '看图');
  assert.equal(withImage.images.length, 1);
  assert.equal(userText([{ id: 'u3', content: [{ type: 'file', attachment: {} }], source: { kind: 'user', rpcId: 'r' } }]), undefined);
  assert.equal(userText([message('u1', 'a'), message('u2', 'b')]), undefined);
  assert.equal(userText([message('u1', '   ')]), undefined);
});
