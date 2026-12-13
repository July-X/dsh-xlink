import assert from 'node:assert/strict';
import test from 'node:test';
import { loadPanel, mountPanel, settle, text } from './lib/lanTransferPanel.mjs';

// 门禁关着时后端回的是 supported=false 的空壳快照（Rust 侧
// lan_transfer::unsupported_snapshot）。面板必须据此显示那句提示，而不是给一个
// 看着能用的界面。
//
// **单独一个文件**：ui/src/shell/bridge.js 在模块加载时就捕获了
// window.__TAURI__.core，同进程里再换一份桥接不生效——桥接是模块级常量。
// 仓库的 test:ui 本来就是每个测试文件一个进程。
test('shows the unsupported notice and no operable UI when the build has the feature off', async (t) => {
  // 假定时器：面板开着 setInterval，用真定时器的话用例失败时进程不会退出。
  t.mock.timers.enable({ apis: ['setInterval'] });
  const calls = [];
  globalThis.window = {
    devicePixelRatio: 2,
    navigator: { userAgent: 'node' },
    __TAURI__: {
      core: { async invoke(cmd, { request }) {
        assert.equal(cmd, 'lan_transfer');
        calls.push(request);
        return { supported: false, device: '', device_id: '', interfaces: [], selected: null, network_error: null,
          network_warning: null, receiving: false, direct_address: null, peers: [], invitation: null,
          transfers: [], folder: '', history: [] };
      } },
      webview: { getCurrentWebview: () => ({ async onDragDropEvent() { return () => {}; } }) },
    },
  };
  globalThis.document = { elementFromPoint() { return null; } };
  const Panel = await loadPanel(t);
  const { root, unmount } = mountPanel(Panel);
  t.after(() => unmount());
  await settle();
  assert.deepEqual(calls, [{ action: 'snapshot' }]);
  assert.match(text(root), /此构建未启用局域网传输/);
  // 门禁关着时不该出现任何可操作的界面。
  assert.doesNotMatch(text(root), /选择局域网网卡/);
  assert.doesNotMatch(text(root), /正在查找附近设备/);
});
