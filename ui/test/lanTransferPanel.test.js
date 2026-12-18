import assert from 'node:assert/strict';
import test from 'node:test';
import { loadPanel, mountPanel, settle, text, walk } from './lib/lanTransferPanel.mjs';

test('shows nearby devices without pairing and never redirects a native drop to a shifted or offline peer', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  const binding = { name: 'test nic', address: '192.168.7.2', netmask: '255.255.255.0', cidr: '192.168.7.0/24' };
  const a = { id: 'full-fingerprint-a', ip: '192.168.7.3', device_id: 'XL-A', device: 'AA01' };
  const b = { id: 'full-fingerprint-b', ip: '192.168.7.4', device_id: 'XL-B', device: 'AA02' };
  const directPeer = { id: 'ab'.repeat(32), ip: '192.168.7.5', device_id: 'XL-ABABABAB', device: 'Direct Peer' };
  const directAddress = `${directPeer.ip}:45678 ${directPeer.id}`;
  const localAddress = `${binding.address}:44444 ${'12'.repeat(32)}`;
  let snapshot = { supported: true, device: 'LOCAL', device_id: 'XL-LOCAL', interfaces: [binding], selected: binding, network_error: null, network_warning: null,
    receiving: true, direct_address: localAddress, peers: [], folder: 'C:/isolated/received',
    invitation: { id: 'incoming', device: b.device, device_id: b.device_id, ip: b.ip, files: [{ name: 'fixture.txt', size: 8 }], total: 8, folder: 'C:/isolated/received' },
    transfers: [
      { id: 'transfer', direction: 'sent', device: a.device, state: 'running', bytes: 1, total: 8, message: null, folder: null },
      { id: 'identity-failure', direction: 'sent', device: b.device, state: 'failed', bytes: 0, total: 8, message: '对端身份校验失败', folder: null },
      { id: 'zero-saved', direction: 'sent', device: '空回执设备', state: 'failed', bytes: 8, total: 8, message: '有文件在传输中损坏（摘要不符）', folder: null },
      { id: 'lost-receipt', direction: 'sent', device: '回执未到设备', state: 'unconfirmed', bytes: 8, total: 8, message: '发送后未收到落盘确认', folder: null },
      { id: 'received', direction: 'received', device: b.device, state: 'saved', bytes: 8, total: 8, message: null, folder: 'C:/isolated/received' },
    ],
    history: [{ id: 'history', direction: 'received', device: b.device, files: ['old.txt'], finished_at: 1, partial: true }],
  };
  const calls = [];
  let dropEvent;
  let unlistened = false;
  let hit;
  let delaySnapshot;
  globalThis.window = {
    devicePixelRatio: 2,
    navigator: { userAgent: 'node' },
    __TAURI__: {
      core: { async invoke(cmd, { request }) {
        assert.equal(cmd, 'lan_transfer');
        calls.push(request);
        if (request.action === 'pick_and_send') throw new Error('请检查文件权限');
        if (request.action === 'connect_direct') {
          if (request.address !== directAddress) throw new Error('请检查完整直连地址');
          snapshot = { ...snapshot, peers: [...snapshot.peers, directPeer] };
        }
        if (request.action === 'snapshot' && delaySnapshot) return delaySnapshot;
        if (request.action === 'accept') snapshot = { ...snapshot, invitation: null };
        return snapshot;
      } },
      webview: { getCurrentWebview: () => ({ async onDragDropEvent(fn) {
        dropEvent = fn;
        return () => { unlistened = true; };
      } }) },
    },
  };
  globalThis.document = { elementFromPoint(x, y) {
    assert.deepEqual([x, y], [30, 20]);
    return hit;
  } };
  const Panel = await loadPanel(t);
  const { root, unmount } = mountPanel(Panel);
  t.after(() => { if (!unlistened) unmount(); });
  const find = (predicate) => walk(root).find(predicate);
  const click = (label) => find((node) => ['el-button', 'button'].includes(node.tag) && text(node) === label).props.onClick();
  const dialogWith = (title) => find((node) => node.tag === 'dialog' && node.props.title === title);
  const close = (title) => dialogWith(title).props['onUpdate:modelValue'](false);
  const cards = () => walk(root).filter((node) => node.dataset.lanPeer);
  const emitDrop = (type) => dropEvent({ payload: { type, position: { x: 60, y: 40 }, paths: ['C:/isolated/sample.txt'] } });
  await settle();
  assert.deepEqual(calls, [{ action: 'snapshot' }]);
  for (const value of ['LOCAL', 'fixture.txt', 'C:/isolated/received']) assert.ok(text(root).includes(value));
  const failed = text(find((node) => node.tag === 'li' && text(node).includes('空回执设备')));
  const unknown = text(find((node) => node.tag === 'li' && text(node).includes('回执未到设备')));
  assert.match(failed, /传输失败.*摘要不符/);
  assert.doesNotMatch(failed, /未确认送达|先在接收端核实|重新发送这一批/);
  assert.match(unknown, /未确认送达.*请先在接收端核实/);
  assert.match(text(root), /正在查找附近设备/);
  assert.doesNotMatch(text(root), /配对设备|配对码/);
  snapshot = { ...snapshot, peers: [a, b] };
  t.mock.timers.tick(1000);
  await settle();
  assert.deepEqual(calls, [{ action: 'snapshot' }, { action: 'snapshot' }]);
  assert.deepEqual(cards().map((card) => card.dataset.lanPeer), [a.id, b.id]);
  assert.match(text(root), /XL-B/);
  find((node) => node.props.id === 'lan-peer-search').props['onUpdate:modelValue']('not discovered');
  await settle();
  assert.equal(cards().length, 0);
  click('直连设备');
  await settle();
  const dialog = dialogWith('局域网直连');
  assert.equal(find((node) => node.props.id === 'lan-own-address').props['model-value'], localAddress);
  const address = find((node) => node.props.id === 'lan-peer-address');
  address.props['onUpdate:modelValue']('incomplete');
  await settle();
  find((node) => node.tag === 'form').props.onSubmit({ preventDefault() {} });
  await settle();
  assert.match(text(dialog), /请检查完整直连地址/);
  address.props['onUpdate:modelValue'](directAddress);
  await settle();
  find((node) => node.tag === 'form').props.onSubmit({ preventDefault() {} });
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'connect_direct', address: directAddress });
  assert.equal(dialogWith('局域网直连'), undefined);
  assert.ok(cards().some((card) => card.dataset.lanPeer === directPeer.id));
  snapshot = { ...snapshot, peers: [a, b] };
  t.mock.timers.tick(1000);
  await settle();
  // supported 为真时不得再显示「此构建未启用局域网传输」——macOS 放开后这一行
  // 是用户看到的第一个信号，它还在就等于功能没开。
  assert.doesNotMatch(text(root), /未启用局域网传输/);
  assert.match(text(root), /传输中.*12%/);
  assert.match(text(root), /传输失败.*对端身份校验失败/);
  // 已保存的接收批次要能一键打开真实落盘目录（应用自建的 received/ 或用户自选目录）。
  const openFolder = find((node) => node.tag === 'el-button' && text(node) === '打开所在目录');
  assert.ok(openFolder.props.icon, '「打开所在目录」必须带图标');
  click('打开所在目录');
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'open_folder', id: 'received' });
  // 历史和保存位置仍是可点击的独立入口。
  for (const label of ['历史记录', '保存位置']) {
    const button = find((node) => node.tag === 'el-button' && text(node) === label);
    assert.ok(button, `找不到按钮 ${label}`);
    assert.ok(button.props.icon, `「${label}」必须带图标`);
  }
  assert.doesNotMatch(text(root), /old.txt/);
  find((node) => node.tag === 'button' && text(node).includes('局域网 IP')).props.onClick();
  await settle();
  assert.ok(dialogWith('本机与网络'));
  assert.equal(walk(dialogWith('本机与网络')).some((node) => node.tag === 'el-switch'), false, '接收开关只在页头工具栏，不在网卡弹窗重复出现');
  assert.doesNotMatch(text(dialogWith('本机与网络')), /允许接收/);
  close('本机与网络');
  click('保存位置');
  await settle();
  assert.ok(text(dialogWith('默认保存位置')).includes('C:/isolated/received'));
  click('选择目录');
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'pick_folder' });
  close('默认保存位置');
  let resolveStale;
  delaySnapshot = new Promise((resolve) => { resolveStale = resolve; });
  t.mock.timers.tick(1000);
  const stale = snapshot;
  click('接受');
  await settle();
  delaySnapshot = undefined;
  resolveStale(stale);
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'accept', id: 'incoming' });
  assert.doesNotMatch(text(root), /fixture.txt/);
  click('历史记录');
  await settle();
  assert.match(text(dialogWith('本机传输历史')), /old.txt.*部分完成/);
  click('打开所在文件夹');
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'open_folder', id: 'history' });
  close('本机传输历史');

  const search = find((node) => node.props.id === 'lan-peer-search');
  search.props['onUpdate:modelValue']('.7.4');
  await settle();
  assert.deepEqual(cards().map((card) => card.dataset.lanPeer), [b.id]);
  find((node) => node.props['aria-label'] === `向设备 ${b.device} 选文件发送`).props.onClick();
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'pick_and_send', peer: b.id });
  assert.match(text(find((node) => node.props.role === 'alert')), /请检查文件权限/);
  search.props['onUpdate:modelValue']('');
  await settle();
  function positionedCards() {
    const [first, second] = cards();
    first.bounds = { left: 0, right: 60, top: 0, bottom: 40 };
    second.bounds = { left: 80, right: 140, top: 0, bottom: 40 };
    return [first, second];
  }
  let [cardA, cardB] = positionedCards();
  hit = cardA;
  emitDrop('enter');
  snapshot = { ...snapshot, peers: [b] };
  t.mock.timers.tick(1000);
  await settle();
  assert.deepEqual(cards().map((card) => card.dataset.lanPeer), [a.id, b.id]);
  emitDrop('drop');
  await settle();
  assert.match(text(root), /目标设备已离线/);
  assert.ok(!calls.some((call) => call.action === 'send_dropped'));

  snapshot = { ...snapshot, peers: [a, b] };
  t.mock.timers.tick(1000);
  await settle();
  [cardA, cardB] = positionedCards();
  hit = cardA;
  emitDrop('enter');
  hit = cardB;
  emitDrop('drop');
  await settle();
  assert.match(text(root), /直接放到目标设备卡片/);
  assert.ok(!calls.some((call) => call.action === 'send_dropped'));

  hit = cardA;
  emitDrop('enter');
  emitDrop('drop');
  await settle();
  assert.deepEqual(calls.at(-1), { action: 'send_dropped', peer: a.id, paths: ['C:/isolated/sample.txt'] });
  unmount();
  assert.equal(unlistened, true);
  const previousCalls = calls.length;
  emitDrop('drop');
  t.mock.timers.tick(1000);
  assert.equal(calls.length, previousCalls);
});
