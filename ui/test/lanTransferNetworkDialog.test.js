import assert from 'node:assert/strict';
import test from 'node:test';
import { loadPanel, mountPanel, settle, text, walk } from './lib/lanTransferPanel.mjs';

test('网卡弹窗只负责切换物理网卡，不重复提供接收开关', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  const wifi = { name: 'WLAN', address: '192.168.110.98', netmask: '255.255.255.0', cidr: '192.168.110.0/24' };
  const wired = { name: '以太网', address: '10.0.0.8', netmask: '255.255.255.0', cidr: '10.0.0.0/24' };
  let snapshot = {
    supported: true, device: 'LOCAL', device_id: 'XL-LOCAL', interfaces: [wifi, wired], selected: wifi,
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
        if (request.action === 'select_interface') snapshot = { ...snapshot, selected: request.interface };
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
  const find = (predicate) => walk(root).find(predicate);
  find((node) => node.tag === 'button' && text(node).includes('局域网 IP')).props.onClick();
  await settle();
  const dialog = find((node) => node.tag === 'dialog' && node.props.title === '本机与网络');
  assert.ok(dialog);
  assert.equal(walk(dialog).some((node) => node.tag === 'el-switch'), false, '弹窗不应有接收开关');
  assert.doesNotMatch(text(dialog), /允许接收|接收已开启|接收已关闭/);
  const select = walk(dialog).find((node) => node.tag === 'el-select');
  assert.ok(select);
  assert.equal(select.props['model-value'], JSON.stringify([wifi.name, wifi.address, wifi.netmask, wifi.cidr]));
  select.props.onChange(JSON.stringify([wired.name, wired.address, wired.netmask, wired.cidr]));
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'select_interface', interface: wired });
  assert.equal(find((node) => node.tag === 'dialog' && node.props.title === '本机与网络').props['model-value'], true, '换卡后弹窗保持打开');
  assert.equal(calls.some((call) => call.action === 'set_receive'), false);
  assert.match(text(root), /局域网 IP 10\.0\.0\.8/);
  const enable = find((node) => node.tag === 'el-button' && text(node) === '开启接收');
  assert.ok(enable);
  assert.equal(enable.props.disabled, false);
  enable.props.onClick();
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'set_receive', enabled: true });
});
