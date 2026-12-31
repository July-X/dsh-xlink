// pstack 中文覆盖层清单生成器：把 zh-CN 译文文件与当前内置快照里的上游原文
// 对起来，逐文件记录译文依据的上游 sha256（运行时据此判断上游是否已变）。
//
//   node scripts/prepare-pstack-i18n.mjs
//
// 上游快照 src-tauri/resources/pstack/ 由 npm run prep:pstack 生成；本脚本只读它。
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const bundle = join(root, 'src-tauri', 'resources', 'pstack');
const localeRoot = join(root, 'src-tauri', 'resources', 'pstack-i18n', 'zh-CN');

const sha256 = (bytes) => createHash('sha256').update(bytes).digest('hex');

function walkMarkdown(dir, out = []) {
  if (!existsSync(dir)) return out;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) walkMarkdown(path, out);
    else if (entry.name.endsWith('.md')) out.push(path);
  }
  return out;
}

if (!existsSync(join(bundle, 'pstack-version.json'))) {
  console.error('[pstack-i18n] 缺少内置快照；先运行 npm run prep:pstack');
  process.exit(1);
}
const version = JSON.parse(readFileSync(join(bundle, 'pstack-version.json'), 'utf8'));
const bundleManifest = JSON.parse(readFileSync(join(bundle, 'bundle-manifest.json'), 'utf8'));

const translatedFiles = [
  ...walkMarkdown(join(localeRoot, 'skills')),
  ...walkMarkdown(join(localeRoot, 'agents')),
]
  .map((path) => relative(localeRoot, path).split('\\').join('/'))
  .sort();

const files = {};
for (const rel of translatedFiles) {
  const upstream = join(bundle, rel);
  if (!existsSync(upstream)) {
    console.error(`[pstack-i18n] 上游快照里没有 ${rel}；跳过`);
    continue;
  }
  files[rel] = sha256(readFileSync(upstream));
}

const manifest = {
  locale: 'zh-CN',
  upstream: {
    version: version.upstreamVersion,
    commit: version.upstreamCommit,
    mirrorTag: bundleManifest.mirrorTag,
    mirrorCommit: bundleManifest.mirrorCommit,
  },
  files,
};
writeFileSync(join(localeRoot, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`);
console.log(`[pstack-i18n] 已写入 ${Object.keys(files).length} 个文件的中文层清单`);
