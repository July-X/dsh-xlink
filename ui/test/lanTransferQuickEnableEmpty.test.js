import assert from 'node:assert/strict';
import test from 'node:test';
import { loadPanel, mountPanel, settle, text, walk } from './lib/lanTransferPanel.mjs';

test('没有可用网卡时一键开启按钮禁用，并在网络弹窗说明原因', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  const snapshot = {
    supported: true, device: 'LOCAL', device_id: 'XL-LOCAL', interfaces: [], selected: null,
    network_error: null, network_warning: null, receiving: false, direct_address: null,
    peers: [], invitation: null, transfers: [], folder: 'C:/isolated/received', history: [],
  };
  const calls = [];
  globalThis.window = {
    devicePixelRatio: 2,
    navigator: { userAgent: 'Windows' },
    __TAURI__: {
      core: { async invoke(cmd, { request }) { calls.push(request); return snapshot; } },
      webview: { getCurrentWebview: () => ({ async onDragDropEvent() { return () => {}; } }) },
    },
  };
  globalThis.document = { elementFromPoint() { return null; } };
  const Panel = await loadPanel(t);
  const { root, unmount } = mountPanel(Panel);
  t.after(unmount);
  await settle();
  const enable = walk(root).find((node) => node.tag === 'el-button' && text(node) === '开启接收');
  assert.ok(enable);
  assert.equal(enable.props.disabled, true);
  assert.deepEqual(calls, [{ action: 'snapshot' }]);
  const network = walk(root).find((node) => node.tag === 'button' && text(node).includes('选择局域网网卡'));
  assert.ok(network);
  network.props.onClick();
  await settle();
  assert.match(text(root), /未找到可用的局域网网卡/);
});
