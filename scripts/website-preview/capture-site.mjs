// 官网整页截图：无头 Edge + CDP，输出 WebP。
// 用法：node scripts/website-preview/capture-site.mjs <站点目录> <页面> <输出路径> [视口宽]
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { readFile, writeFile } from 'node:fs/promises';
import { mkdtempSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const [, , siteRoot, page = 'index.html', outPath = 'shot.webp', widthArg = '1440'] = process.argv;
const WIDTH = Number(widthArg);
const PORT = Number(process.env.SITE_CAPTURE_PORT || 38124);

const MIME = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.png': 'image/png', '.webp': 'image/webp' };
const root = path.resolve(siteRoot);
const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url, 'http://127.0.0.1');
    const rel = decodeURIComponent(url.pathname === '/' ? '/index.html' : url.pathname);
    const file = path.join(root, rel);
    if (!file.startsWith(root + path.sep)) throw new Error('outside');
    const body = await readFile(file);
    res.writeHead(200, { 'content-type': MIME[path.extname(file)] || 'application/octet-stream' });
    res.end(body);
  } catch {
    res.writeHead(404); res.end('not found');
  }
});
await new Promise((resolve, reject) => { server.once('error', reject); server.listen(PORT, '127.0.0.1', resolve); });

const profile = mkdtempSync(path.join(os.tmpdir(), 'dsh-website-site-'));
const EDGE = process.env.BROWSER_EXECUTABLE || 'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe';
const proc = spawn(EDGE, [
  '--headless=new', '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--no-proxy-server',
  '--remote-debugging-port=' + (PORT + 1),
  '--user-data-dir=' + profile,
  'about:blank',
], { stdio: 'inherit', windowsHide: true });

let spawnError;
proc.on('error', (error) => { spawnError = error; });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function targets() {
  for (let i = 0; i < 80; i++) {
    if (spawnError) throw spawnError;
    try {
      const res = await fetch('http://127.0.0.1:' + (PORT + 1) + '/json/list', { signal: AbortSignal.timeout(1000) });
      const list = await res.json();
      if (list && list.length) return list;
    } catch { /* 端口还没起来 */ }
    await sleep(250);
  }
  throw new Error('CDP 端口没起来');
}

let ws;
try {
  const list = await targets();
  const target = list.find((t) => t.type === 'page' && t.webSocketDebuggerUrl) || list[0];
  ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = (e) => reject(new Error('WebSocket 打不开: ' + (e && e.message))); });

  let id = 0;
  const send = (method, params = {}) => new Promise((resolve, reject) => {
    const myId = ++id;
    const timer = setTimeout(() => reject(new Error(method + ': 超时')), 60000);
    const onMessage = (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id !== myId) return;
      clearTimeout(timer);
      ws.removeEventListener('message', onMessage);
      if (msg.error) reject(new Error(method + ': ' + JSON.stringify(msg.error)));
      else resolve(msg.result);
    };
    ws.addEventListener('message', onMessage);
    ws.send(JSON.stringify({ id: myId, method, params }));
  });

  await send('Page.enable');
  await send('Runtime.enable');
  await send('Emulation.setDeviceMetricsOverride', { width: WIDTH, height: 900, deviceScaleFactor: 1, mobile: WIDTH < 600 });
  await send('Page.navigate', { url: 'http://127.0.0.1:' + PORT + '/' + page });

  const evalJs = async (expression) => {
    const out = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
    return out && out.result ? out.result.value : undefined;
  };
  for (let i = 0; i < 80; i++) {
    if (await evalJs('document.readyState') === 'complete') break;
    await sleep(250);
  }
  // 整页截图前把懒加载图片改成立即加载，否则视口外的图永远不会 load，整页会缺图。
  await evalJs("document.querySelectorAll('img[loading=lazy]').forEach((img) => { img.loading = 'eager'; })");
  for (let i = 0; i < 60; i++) {
    if (await evalJs("Array.from(document.images).every((img) => img.complete)")) break;
    await sleep(250);
  }
  await sleep(600);

  // 横向溢出检查：响应式验收要能一眼看出溢出元素。
  const layout = await evalJs("(() => { const d = document.documentElement; const wide = Array.from(document.querySelectorAll('body *')).filter((el) => el.getBoundingClientRect().right > d.clientWidth + 1).map((el) => el.tagName + '.' + (typeof el.className === 'string' ? el.className : '')).slice(0, 6); return JSON.stringify({ clientWidth: d.clientWidth, scrollWidth: d.scrollWidth, wide }); })()");
  console.log('layout ' + layout);

  const metrics = await send('Page.getLayoutMetrics');
  const size = metrics.cssContentSize;
  // 把视口拉到整页高度再截：captureBeyondViewport 的大裁剪面会漏绘部分图片。
  await send('Emulation.setDeviceMetricsOverride', { width: Math.ceil(size.width), height: Math.ceil(size.height), deviceScaleFactor: 1, mobile: WIDTH < 600 });
  await sleep(1500);
  const shot = await send('Page.captureScreenshot', { format: 'webp', quality: 82 });
  await writeFile(outPath, Buffer.from(shot.data, 'base64'));
  console.log('wrote ' + outPath + ' (' + size.width + 'x' + size.height + ')');
} finally {
  try { if (ws) ws.close(); } catch { /* ignore */ }
  const closed = new Promise((resolve) => { if (proc.exitCode !== null || spawnError) resolve(); else proc.once('close', resolve); });
  proc.kill();
  await Promise.race([closed, sleep(3000)]);
  server.close();
  try { rmSync(profile, { recursive: true, force: true, maxRetries: 4, retryDelay: 250 }); }
  catch { console.warn('临时浏览器档案尚被占用，请在浏览器退出后清理：' + profile); }
}
