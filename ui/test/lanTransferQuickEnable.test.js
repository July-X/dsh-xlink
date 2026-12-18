import assert from 'node:assert/strict';
import test from 'node:test';
import { loadPanel, mountPanel, settle, text, walk } from './lib/lanTransferPanel.mjs';

const binding = { name: 'WLAN', address: '192.168.110.98', netmask: '255.255.255.0', cidr: '192.168.110.0/24' };

test('工具栏一键开启或关闭接收；自动选中网卡但未开启时不显示绿色已连接态', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  let snapshot = {
    supported: true, device: 'LOCAL', device_id: 'XL-LOCAL', interfaces: [binding], selected: binding,
    network_error: null, network_warning: null, receiving: false, direct_address: null,
    peers: [], invitation: null, transfers: [], folder: 'C:/isolated/received', history: [],
  };
  const calls = [];
  globalThis.window = {
    devicePixelRatio: 2,
    navigator: { userAgent: 'Windows' },
    __TAURI__: {
      core: { async invoke(cmd, { request }) {
        assert.equal(cmd, 'lan_transfer');
        calls.push(request);
        if (request.action === 'set_receive') snapshot = { ...snapshot, receiving: request.enabled };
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
  assert.deepEqual(calls, [{ action: 'snapshot' }]);
  assert.match(text(root), /局域网 IP 192\.168\.110\.98/);
  assert.match(text(root), /接收已关闭/);
  const network = () => walk(root).find((node) => node.tag === 'button' && text(node).includes('局域网 IP'));
  assert.doesNotMatch(String(network().props.class || ''), /\bconnected\b/, '自动选了网卡但尚未接收时不应显示绿色状态');

  const enable = walk(root).find((node) => node.tag === 'el-button' && text(node) === '开启接收');
  assert.ok(enable, '页头工具栏应有一键开启接收按钮');
  assert.equal(enable.props.type, 'primary');
  assert.ok(enable.props.icon);
  enable.props.onClick();
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'set_receive', enabled: true });
  assert.match(text(root), /接收已开启/);
  assert.match(String(network().props.class || ''), /\bconnected\b/);

  const disable = walk(root).find((node) => node.tag === 'el-button' && text(node) === '关闭接收');
  assert.ok(disable, '已开启后同一位置可直接一键关闭');
  disable.props.onClick();
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'set_receive', enabled: false });
  assert.match(text(root), /接收已关闭/);
  assert.doesNotMatch(String(network().props.class || ''), /\bconnected\b/);
});
