import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { browser } from '@wdio/globals';

const invoke = (command, args = {}) => browser.executeAsync((command, args, done) => {
  window.__TAURI__.core.invoke(command, args).then(done, error => done({ error: String(error) }));
}, command, args);

async function clickVisible(selector, text, withinSource = '') {
  await browser.waitUntil(() => browser.execute((selector, text, withinSource) => {
    const row = [...document.querySelectorAll('.hook-endpoint')].find(el =>
      el.querySelector('.hook-endpoint__title span')?.textContent === withinSource);
    const scope = withinSource ? row : document;
    const target = [...(scope?.querySelectorAll(selector) || [])].find(el =>
      el.getClientRects().length && el.textContent.includes(text));
    if (target) target.click();
    return !!target;
  }, selector, text, withinSource), { timeout: 20_000, timeoutMsg: '找不到可见控件 ' + text });
}

async function freePort() {
  const server = createServer().listen(0, '127.0.0.1');
  await once(server, 'listening');
  const { port } = server.address();
  await new Promise(resolve => server.close(resolve));
  return port;
}

function modernClient(url, token) {
  const version = '2026-07-28';
  let id = 0;
  return async function request(method, params = {}) {
    const response = await fetch(url, {
      method: 'POST',
      headers: {
        Authorization: 'Bearer ' + token, 'Content-Type': 'application/json',
        Accept: 'application/json, text/event-stream', 'MCP-Protocol-Version': version,
        'Mcp-Method': method, ...(params.name ? { 'Mcp-Name': params.name } : {}),
      },
      body: JSON.stringify({ jsonrpc: '2.0', id: ++id, method, params: { ...params, _meta: {
        'io.modelcontextprotocol/protocolVersion': version,
        'io.modelcontextprotocol/clientInfo': { name: 'xlink-hook-e2e', version: '1' },
        'io.modelcontextprotocol/clientCapabilities': {},
      } } }),
    });
    const rpc = await response.json();
    assert.equal(response.status, 200, JSON.stringify(rpc));
    assert.equal(rpc.id, id);
    assert.equal(rpc.result?.resultType, 'complete');
    return rpc.result;
  };
}

describe('远程 MCP 投递与回执', function () {
  this.timeout(100_000);

  it('从面板启用一个来源，通过其 LAN 地址投递，再用桌面收件箱核对回执', async () => {
    const { interfaces } = await invoke('hooks_status');
    const nic = interfaces?.find(i => !/virtual|vethernet|vmware|wsl|docker/i.test(i.name)) ?? interfaces?.[0];
    assert.ok(nic, '需要可用的私网网卡');
    const port = await freePort();
    const status = await invoke('hooks_save_config', {
      enabled: true, interfaceName: nic.name, bindIp: nic.address, netmask: nic.netmask, allowedSubnets: [], port,
    });
    assert.equal(status.running, true, status.last_error || status.error);
    let sourceId;
    try {
      const name = 'MCP 构建助手 ' + Date.now();
      const { endpoint, token } = await invoke('hooks_create_endpoint', { name, allowedKinds: ['text', 'parameters'] });
      sourceId = endpoint.id;
      assert.equal(endpoint.mcp_enabled, false);
      await clickVisible('.nav-item', 'Hook');
      await clickVisible('.hook-tabs [role="tab"]', '接入点');
      await clickVisible('.hook-endpoint__address .el-switch', '允许 MCP 调用', name);
      const url = 'http://' + nic.address + ':' + port + '/mcp/hooks/' + endpoint.id;
      await browser.waitUntil(() => browser.execute(url =>
        [...document.querySelectorAll('.hook-endpoint code.hook-mono')].some(el => el.textContent === url),
      url), { timeout: 20_000, timeoutMsg: '面板未显示运行中接入点的 MCP 地址' });
      const rpc = modernClient(url, token);
      const discovery = await rpc('server/discover');
      assert.ok(discovery.supportedVersions.includes('2026-07-28'));
      assert.deepEqual((await rpc('tools/list')).tools.map(t => t.name), ['hook_submit', 'hook_receipt']);
      const args = { external_id: 'build-128', occurred_at: new Date().toISOString(),
        title: 'Win64 #128', text: 'MCP 投递的合成构建结果', parameters: { build: 128 } };
      const send = () => rpc('tools/call', { name: 'hook_submit', arguments: args });
      const first = (await send()).structuredContent;
      assert.equal(first.state, 'ready');
      assert.deepEqual((await send()).structuredContent, first);
      const receipt = (await rpc('tools/call', { name: 'hook_receipt', arguments: { event_id: first.event_id } })).structuredContent;
      assert.equal(receipt.event_id, first.event_id);
      assert.equal(receipt.state, 'ready');
      const { event } = await invoke('hooks_event_detail', { eventId: first.event_id });
      assert.equal(event.received_at, receipt.received_at);
      assert.equal(event.body_text, args.text);
      assert.equal(event.endpoint_id, endpoint.id);
      await clickVisible('.hook-tabs [role="tab"]', '收件箱');
      await browser.waitUntil(() => browser.execute(() =>
        [...document.querySelectorAll('.hook-row')].some(el => el.getClientRects().length && el.textContent.includes('Win64 #128'))),
      { timeout: 20_000, timeoutMsg: 'MCP 消息未出现在桌面收件箱' });
    } finally {
      try {
        if (sourceId) await invoke('hooks_delete_endpoint', { id: sourceId });
      } finally {
        await invoke('hooks_save_config', { enabled: false, port, disableOnly: true });
      }
    }
  });
});
