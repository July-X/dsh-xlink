import assert from 'node:assert/strict';
import { test } from 'node:test';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { spawnSync } from 'node:child_process';

const preload = new URL('../src-tauri/src/kernel/startup-cache.mjs', import.meta.url).href;
function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'xlink-resolve-cache-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const kernel = path.join(root, 'kernel');
  fs.mkdirSync(path.join(kernel, 'node_modules/demo'), { recursive: true });
  fs.writeFileSync(path.join(kernel, 'package.json'), '{"type":"module","version":"1"}');
  fs.writeFileSync(path.join(kernel, 'node_modules/demo/package.json'), '{"type":"module","exports":"./one.mjs"}');
  fs.writeFileSync(path.join(kernel, 'node_modules/demo/one.mjs'), 'export default 42;');
  fs.writeFileSync(path.join(kernel, 'entry.mjs'), "import value from 'demo'; export default value;");
  return { root, kernel, cache: path.join(root, 'runtime/cache.json') };
}
function run(f, extra = {}) {
  const env = {};
  for (const name of ['PATH', 'Path', 'SystemRoot', 'WINDIR', 'PATHEXT']) if (process.env[name]) env[name] = process.env[name];
  for (const name of ['HOME', 'USERPROFILE', 'DSH_HOME', 'DSH_XLINK_HOME', 'TEMP', 'TMP']) env[name] = f.root;
  Object.assign(env, extra);
  const source = `import {installCache} from ${JSON.stringify(preload)};
    import fs from 'node:fs';
    const target = ${JSON.stringify(path.join(fs.realpathSync(f.kernel), 'node_modules/demo/one.mjs'))};
    const existsSync = fs.existsSync;
    let targetChecks = 0;
    fs.existsSync = file => { if (file === target) targetChecks++; return existsSync(file); };
    const cache=installCache(${JSON.stringify(f.kernel)},${JSON.stringify(f.cache)});
    const value=(await import(${JSON.stringify(pathToFileURL(path.join(f.kernel, 'entry.mjs')).href)})).default;
    cache?.flush(); console.log(JSON.stringify({value,stats:cache?.stats(),targetChecks})); cache?.stop();`;
  const result = spawnSync(process.execPath, ['--input-type=module', '--eval', source], { env, cwd: f.root, encoding: 'utf8', windowsHide: true, timeout: 10000 });
  assert.equal(result.status, 0, result.stderr || result.error?.message);
  return JSON.parse(result.stdout.trim());
}

test('只读内核模块第二次解析命中持久缓存，执行结果一致', t => {
  const f = fixture(t);
  const cold = run(f);
  const warm = run(f);
  assert.equal(cold.value, 42);
  assert.equal(warm.value, 42);
  assert.ok(cold.stats.misses > 0);
  assert.ok(warm.stats.hits > 0);
});

test('损坏的缓存、越界 URL 与非法格式均回退原生解析', t => {
  const f = fixture(t);
  fs.mkdirSync(path.dirname(f.cache), { recursive: true });
  fs.writeFileSync(f.cache, '{broken');
  assert.equal(run(f).value, 42);
  const saved = JSON.parse(fs.readFileSync(f.cache, 'utf8'));
  for (const invalid of [{ url: 'file:///outside.mjs', format: 'module' }, { url: saved.entries[0][1].url, format: 'invalid' }]) {
    const broken = structuredClone(saved);
    broken.entries = broken.entries.map(([key]) => [key, invalid]);
    fs.writeFileSync(f.cache, JSON.stringify(broken));
    assert.equal(run(f).value, 42);
  }
});

test('安装清单变化使旧解析缓存失效', t => {
  const f = fixture(t);
  run(f);
  fs.writeFileSync(path.join(f.kernel, 'package.json'), '{"type":"module","version":"changed-install"}');
  const next = run(f);
  assert.equal(next.value, 42);
  assert.equal(next.stats.hits, 0);
  assert.ok(next.stats.misses > 0);
});

test('缓存指向的文件消失时重新解析更新后的包入口', t => {
  const f = fixture(t);
  run(f);
  fs.unlinkSync(path.join(f.kernel, 'node_modules/demo/one.mjs'));
  fs.writeFileSync(path.join(f.kernel, 'node_modules/demo/two.mjs'), 'export default 43;');
  fs.writeFileSync(path.join(f.kernel, 'node_modules/demo/package.json'), '{"type":"module","exports":"./two.mjs"}');
  assert.equal(run(f).value, 43);
});

test('工作区和动态插件不进入内核解析缓存', t => {
  const f = fixture(t);
  const plugin = path.join(f.root, 'plugin.mjs');
  fs.writeFileSync(plugin, 'export default 77;');
  fs.writeFileSync(path.join(f.kernel, 'entry.mjs'), `import value from ${JSON.stringify(pathToFileURL(plugin).href)}; export default value;`);
  assert.equal(run(f).value, 77);
  fs.writeFileSync(plugin, 'export default 78;');
  assert.equal(run(f).value, 78);
  assert.ok(!fs.existsSync(f.cache), '没有安装树内的解析结果时不产生缓存');
});

test('缓存不可写或使用自定义 Node 选项时仍可启动', t => {
  const f = fixture(t);
  const blocker = path.join(f.root, 'blocker');
  fs.writeFileSync(blocker, 'file');
  assert.equal(run({ ...f, cache: path.join(blocker, 'cache.json') }).value, 42);
  const custom = run(f, { NODE_OPTIONS: '--conditions=custom' });
  assert.equal(custom.value, 42);
  assert.equal(custom.stats, undefined);
});

test('缓存保持 CommonJS / ESM 条件导出和 JSON 属性的解析语义', t => {
  const f = fixture(t);
  const demo = path.join(f.kernel, 'node_modules/demo');
  fs.writeFileSync(path.join(demo, 'package.json'), '{"type":"module","exports":{"import":"./one.mjs","require":"./two.cjs"}}');
  fs.writeFileSync(path.join(demo, 'two.cjs'), 'module.exports = 43;');
  fs.writeFileSync(path.join(f.kernel, 'data.json'), '{"value":44}');
  fs.writeFileSync(path.join(f.kernel, 'entry.mjs'), `
    import value from 'demo'; import data from './data.json' with {type:'json'};
    import {createRequire} from 'node:module';
    export default [value, createRequire(import.meta.url)('demo'), data.value];`);
  assert.deepEqual(run(f).value, [42, 43, 44]);
  const warm = run(f);
  assert.deepEqual(warm.value, [42, 43, 44]);
  assert.ok(warm.stats.hits > 0);
});

test('解析失败不会被持久化，后续出现的包仍可正常加载', t => {
  const f = fixture(t);
  fs.writeFileSync(path.join(f.kernel, 'entry.mjs'), `
    let value = 0; try { value = (await import('later')).default; } catch {}
    export default value;`);
  assert.equal(run(f).value, 0);
  fs.mkdirSync(path.join(f.kernel, 'node_modules/later'));
  fs.writeFileSync(path.join(f.kernel, 'node_modules/later/package.json'), '{"type":"module","exports":"./entry.mjs"}');
  fs.writeFileSync(path.join(f.kernel, 'node_modules/later/entry.mjs'), 'export default 45;');
  assert.equal(run(f).value, 45);
});

test('同目录兄弟模块在首次启动也能复用包解析', t => {
  const f = fixture(t);
  for (const name of ['a', 'b']) fs.writeFileSync(path.join(f.kernel, name + '.mjs'), "export {default} from 'demo';");
  fs.writeFileSync(path.join(f.kernel, 'entry.mjs'), "import a from './a.mjs'; import b from './b.mjs'; export default a+b;");
  const cold = run(f);
  assert.equal(cold.value, 84);
  assert.ok(cold.stats.hits > 0);
});

test('同一只读目标由不同缓存键引用时，每个新进程只检查一次', t => {
  const f = fixture(t);
  fs.writeFileSync(path.join(f.kernel, 'entry.mjs'), `
    import a from 'demo'; import b from './node_modules/demo/one.mjs'; export default a+b;`);
  const alias = path.join(f.root, 'kernel-alias');
  fs.symlinkSync(f.kernel, alias, 'junction');
  const aliased = { ...f, kernel: alias };
  assert.equal(run(aliased).value, 84);
  const warm = run(aliased);
  assert.equal(warm.value, 84);
  assert.ok(warm.stats.hits >= 2);
  assert.equal(warm.targetChecks, 1);
});
