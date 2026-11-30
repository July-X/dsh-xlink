import assert from 'node:assert/strict';
import test from 'node:test';
import {
  MODEL_ID,
  buildProfilePatch,
  compareVersions,
  evaluate,
  newestKernel,
  parseLaunchUrl,
} from './side-chat-p0-probe.mjs';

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

test('临时 profile 的 patch 挂两个同名模型路由，默认指向 fake-a', () => {
  const patch = buildProfilePatch({ portA: 1111, portB: 2222 });
  assert.match(patch, /provider: fake-a/u);
  assert.match(patch, /provider: fake-b/u);
  assert.match(patch, /baseURL: http:\/\/127\.0\.0\.1:1111\/v1/u);
  assert.match(patch, /baseURL: http:\/\/127\.0\.0\.1:2222\/v1/u);
  assert.match(patch, /apiKeyEnv: P0_FAKE_A_KEY/u);
  assert.equal(patch.split(`- id: ${MODEL_ID}`).length - 1, 2);
  assert.match(patch, /- id: agent-default-model\n  config:\n    provider: fake-a/u);
});

test('一条 P0 条目只要有任一断言不通过就整体不通过', () => {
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
