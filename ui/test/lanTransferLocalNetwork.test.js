import assert from 'node:assert/strict';
import test from 'node:test';
import { loadPanel, mountPanel, settle, text, walk } from './lib/lanTransferPanel.mjs';

test('explains a macOS local-network block and offers a terminal restart', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  const binding = { name: 'en0', address: '192.168.7.2', netmask: '255.255.255.0', cidr: '192.168.7.0/24' };
  const snapshot = {
    supported: true, device: 'LOCAL', device_id: 'XL-LOCAL', interfaces: [binding], selected: binding,
    network_error: null,
    network_warning: 'macOS 拒绝了局域网连接：未签名的构建不会弹出「本地网络」授权。',
    local_network_blocked: true, terminal_restart: true,
    receiving: true, direct_address: null, peers: [], invitation: null, transfers: [],
    folder: '/tmp/received', history: [],
  };
  const calls = [];
  globalThis.window = {
    devicePixelRatio: 2,
    navigator: { userAgent: 'Macintosh' },
    __TAURI__: {
      core: { async invoke(cmd, { request }) {
        assert.equal(cmd, 'lan_transfer');
        calls.push(request);
        return snapshot;
      } },
      webview: { getCurrentWebview: () => ({ async onDragDropEvent() { return () => {}; } }) },
    },
  };
  globalThis.document = { elementFromPoint() { return null; } };
  const Panel = await loadPanel(t);
  const { root, unmount } = mountPanel(Panel);
  t.after(unmount);
  await settle();
  assert.match(text(root), /macOS 拒绝了局域网连接/);
  const restart = walk(root).find((node) => ['el-button', 'button'].includes(node.tag) && text(node) === '在终端中重新启动');
  assert.ok(restart, '未签名构建的拦截提示旁应有终端重启入口');
  restart.props.onClick();
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'restart_from_terminal' });
  assert.match(text(root), /已尝试在终端中启动新实例/);
});
