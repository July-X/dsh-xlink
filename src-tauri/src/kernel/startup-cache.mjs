// 只缓存只读内核安装树内的解析结果；工作区、profile 与插件目录仍走 Node 原生解析。
import * as module from 'node:module';
import fs from 'node:fs';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { isMainThread } from 'node:worker_threads';

export function installCache(root, file) {
  // 自定义预加载器可能动态改变解析语义，不能用缓存绕过它们。
  if (!isMainThread || !module.registerHooks || process.env.NODE_OPTIONS?.trim()) return;
  root = fs.realpathSync(root);
  const prefix = pathToFileURL(root + path.sep).href;
  const stamp = ['package.json', 'pnpm-lock.yaml', 'package-lock.json', 'node_modules/.modules.yaml'].map(name => {
    try {
      const stat = fs.statSync(path.join(root, name));
      return [name, stat.size, stat.mtimeMs, stat.ctimeMs];
    } catch { return [name, null]; }
  });
  const identity = createHash('sha256').update(JSON.stringify([
    1, root, stamp, process.version, process.platform, process.arch, process.execArgv,
  ])).digest('hex');
  let entries = new Map();
  try {
    const saved = JSON.parse(fs.readFileSync(file, 'utf8'));
    if (saved.identity === identity && Array.isArray(saved.entries)) entries = new Map(saved.entries);
  } catch { /* 缓存缺失或损坏时重新学习，不影响启动。 */ }
  let dirty = false;
  let hits = 0;
  let misses = 0;
  const parentDirectories = new Map();
  const checkedTargets = new Set();
  const inside = url => typeof url === 'string' && url.startsWith(prefix) && new URL(url).href === url;
  function usable(cached) {
    if (!cached || !formats.has(cached.format)) return false;
    if (checkedTargets.has(cached.url)) return true;
    // 同一只读目标可以由多个缓存键引用。每个新进程仍检查一次，缺失时回退原生解析。
    try {
      if (!inside(cached.url) || !fs.existsSync(fileURLToPath(cached.url))) return false;
      checkedTargets.add(cached.url);
      return true;
    } catch { return false; }
  }
  const formats = new Set([undefined, null, 'module', 'commonjs', 'json', 'addon', 'wasm', 'module-typescript', 'commonjs-typescript']);
  const hooks = module.registerHooks({
    resolve(specifier, context, nextResolve) {
      if (specifier.startsWith('node:')) return nextResolve(specifier, context);
      const parent = context.parentURL;
      let directory = parentDirectories.get(parent);
      if (directory === undefined) {
        if (!inside(parent)) return nextResolve(specifier, context);
        directory = new URL('.', parent).href;
        parentDirectories.set(parent, directory);
      }
      // 原生文件解析以目录为基准，同目录的兄弟模块在首轮启动就能共用结果。
      const key = JSON.stringify([directory, specifier, context.conditions, context.importAttributes]);
      const cached = entries.get(key);
      if (usable(cached)) {
        hits++;
        return { ...cached, shortCircuit: true };
      }
      misses++;
      const resolved = nextResolve(specifier, context);
      if (inside(resolved.url)) {
        entries.set(key, resolved);
        dirty = true;
      }
      return resolved;
    },
    load(url, context, nextLoad) { return nextLoad(url, context); },
  });
  function flush() {
    if (!dirty) return;
    const temporary = `${file}.${process.pid}.tmp`;
    try {
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(temporary, JSON.stringify({ identity, entries: [...entries] }));
      fs.renameSync(temporary, file);
      dirty = false;
    } catch {
      try { fs.unlinkSync(temporary); } catch { /* 缓存不可写时仍按原路径运行。 */ }
    }
  }
  // Windows 停止内核会终止进程树，不能等 exit 才落盘。无新解析时不写盘。
  const timer = setInterval(flush, 1000);
  timer.unref();
  process.once('beforeExit', flush);
  return {
    flush,
    stats: () => ({ hits, misses }),
    stop() { clearInterval(timer); process.off('beforeExit', flush); hooks.deregister(); },
  };
}

const root = process.env.DSH_XLINK_KERNEL_ROOT;
const file = process.env.DSH_XLINK_RESOLVE_CACHE;
if (root && file) {
  try { installCache(root, file); } catch { /* 不支持或初始化失败时保留原生解析。 */ }
}
