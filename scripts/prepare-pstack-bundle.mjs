// pstack 内置快照资源管线：从镜像仓的发布 tag 产出随应用打包的
// src-tauri/resources/pstack/（含 bundle-manifest.json）。
//
// 两种输入模式（设计稿 docs/features/extensions/pstack-skill-mirror-design.md §2.6）：
//   PSTACK_BUNDLE_TAG=mirror/v0.15.51-aa9d1df node scripts/prepare-pstack-bundle.mjs
//     CI / 发布：浅克隆镜像仓该 tag（禁用 autocrlf，保证字节与镜像仓一致）。
//   PSTACK_BUNDLE_DIR=F:/DevScratch/dsh-xlink/pstack-mirror node scripts/prepare-pstack-bundle.mjs
//     本地开发联调：直接读一份镜像 checkout 的当前 HEAD 与内容。
// 两个都没设时按固定 tag（下方 DEFAULT_TAG）取——`npm run prep:pstack` 开箱可用。
// 例外是 CI：`CI=true` 时两者都没设会直接报错退出，发布/CI 的 tag 必须由
// workflow 显式解析并传入，禁止静默使用本地开发兜底。
//
// 校验模式：
//   node scripts/prepare-pstack-bundle.mjs --check
//   逐文件比对 bundle-manifest.json 的 sha256（含无多余/缺失文件），核对
//   mirrorTag / mirrorCommit / contentSha256 与 skills/pstack-dsh/SKILL.md。
//   缺 bundle 目录或任一项被篡改都 exit 1——发布门禁靠它挡住「装进安装包的
//   不是镜像仓那一版」。
//
// 判据与镜像仓 CI（.github/scripts/validate.mjs）保持同一套核心项：contentSha256
// 可重算、技能清单一致、适配层在、LICENSE 在、无禁用目录、无符号链接/junction、
// 体积 ≤ 1.5 MB 且文件数 ≤ 400。
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const outputBase = join(root, 'src-tauri', 'resources', 'pstack');
const bundleManifestName = 'bundle-manifest.json';
const checkMode = process.argv.includes('--check');

/** 镜像仓权威地址：中央库 id 走 `parse_spec` 的 URL 分支，必须写完整 URL。 */
const MIRROR_URL = 'https://github.com/July-X/pstack-mirror';
/** 当前发布 tag（`protect` 兜底值，可用 PSTACK_BUNDLE_TAG 覆盖）。 */
const DEFAULT_TAG = 'mirror/v0.15.51-aa9d1df';
const ADAPTER = 'pstack-dsh';
const MAX_BYTES = 1.5 * 1024 * 1024;
const MAX_FILES = 400;
/** 不带进安装包的仓库自身文件：git 元数据、同步暂存与 Actions 工作流。 */
const EXCLUDED_DIRS = ['.git', '.staging', '.github'];
/** 设计稿 §2.3 的禁用路径（相对镜像仓根）。 */
const BANNED_PATHS = [
  'assets',
  'docs/guide/images',
  'automations',
  'skills/statechart/scripts/lean',
  'skills/statechart/scripts/test/corpus',
];

function fail(message) {
  console.error(`[pstack-bundle] ${message}`);
  process.exit(1);
}

function sha256(buffer) {
  return createHash('sha256').update(buffer).digest('hex');
}

function sha256File(path) {
  return sha256(readFileSync(path));
}

function isLinkLike(path) {
  try {
    return lstatSync(path).isSymbolicLink();
  } catch {
    return false;
  }
}

/** 递归收集目录内的普通文件（POSIX 相对路径，排序）。遇到链接直接报错。 */
function walkFiles(dir, base = dir) {
  if (!existsSync(dir)) return [];
  const out = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.name === '.git') {
      // 顶层 `.git` 是这份 checkout 自身的元数据；子目录里再出现就是嵌套
      // 仓库/子模块——它的内容不在 tag 树的普通文件里，打进去等于发布一份
      // 来路不明、且与 `--check` 逐文件清单对不上的东西，直接拒绝。
      if (dir === base) continue;
      fail(`发现嵌套 .git：${full}；镜像内容里不应有子仓库或子模块，拒绝打包`);
    }
    // 仓库自身文件（同步暂存 / Actions 工作流）在任何深度都不算内容。
    if (entry.name === '.staging' || entry.name === '.github') continue;
    if (isLinkLike(full)) fail(`内容树里不允许符号链接/junction：${full}`);
    if (entry.isDirectory()) out.push(...walkFiles(full, base));
    else if (entry.isFile()) out.push(relative(base, full).split('\\').join('/'));
  }
  return out.sort();
}

/**
 * 镜像仓把上游 README 原样接在镜像说明之后（`.github/scripts/sync.mjs` 的
 * `buildReadme`），contentSha256 只哈希上游正文。这里按同一个分隔符取回正文，
 * 让 `--check` 能在安装包资源上独立重算 contentSha256。
 */
function upstreamReadmeText(mirrorReadme) {
  const MARK = '\n---\n';
  const at = mirrorReadme.indexOf(MARK);
  if (at < 0) fail('镜像仓 README.md 缺少镜像说明与上游正文的分隔线（`---`），无法重算 contentSha256');
  return mirrorReadme.slice(at + MARK.length).trimStart();
}

/** 镜像仓 `.gitignore` = 上游原文 + 本仓追加段；contentSha256 只哈希上游原文。 */
function upstreamGitignoreText(mirrorGitignore) {
  const suffix = '\n# pstack-mirror（镜像仓自身）\n.staging/\n*.tmp\n*.tmp-*\n.backup-*\n';
  if (!mirrorGitignore.endsWith(suffix)) {
    fail('镜像仓 .gitignore 的追加段与预期不符（镜像仓 sync 脚本可能改过），无法重算 contentSha256');
  }
  return mirrorGitignore.slice(0, -suffix.length);
}

/**
 * 内容层哈希：与镜像仓 `computeContentLayer` 逐字节一致——按相对路径排序，
 * 每条写入 `路径 \0 内容 \0`。只含上游内容层（不含适配层 pstack-dsh、元数据、
 * .github 与镜像说明）。
 */
function computeContentLayer(dir) {
  const sources = [];
  for (const rel of walkFiles(dir)) {
    if (rel.startsWith(`skills/${ADAPTER}/`)) continue;
    if (rel.startsWith('skills/') || rel.startsWith('agents/') || rel.startsWith('docs/')) {
      sources.push(rel);
      continue;
    }
    if (rel === 'LICENSE' || rel === 'plugin.json' || rel === '.cursor-plugin/plugin.json') {
      sources.push(rel);
      continue;
    }
    if (rel === 'README.md' || rel === '.gitignore') sources.push(rel);
  }
  sources.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const hash = createHash('sha256');
  let bytes = 0;
  for (const rel of sources) {
    const buffer =
      rel === 'README.md'
        ? Buffer.from(upstreamReadmeText(readFileSync(join(dir, rel), 'utf8')), 'utf8')
        : rel === '.gitignore'
          ? Buffer.from(upstreamGitignoreText(readFileSync(join(dir, rel), 'utf8')), 'utf8')
          : readFileSync(join(dir, rel));
    hash.update(rel, 'utf8');
    hash.update('\0');
    hash.update(buffer);
    hash.update('\0');
    bytes += buffer.length;
  }
  return { contentSha256: hash.digest('hex'), fileCount: sources.length, bytes };
}

function readJson(path, what) {
  if (!existsSync(path)) fail(`缺少 ${what}：${path}`);
  try {
    return JSON.parse(readFileSync(path, 'utf8'));
  } catch (error) {
    fail(`${what} 不是合法 JSON（${path}）：${error.message}`);
  }
}

function frontmatterBlock(text) {
  const match = /^---\r?\n([\s\S]*?)\r?\n---/.exec(text);
  return match ? match[1] : null;
}

function frontmatterName(text) {
  const block = frontmatterBlock(text);
  if (!block) return null;
  const line = /^name:\s*(.+)$/m.exec(block);
  return line ? line[1].trim().replace(/^["']|["']$/g, '') : null;
}

/**
 * 存储层扫描（`manage.rs::walk_package`）会跳过缺 description 的技能，种入时
 * 不报错、只写一条进度；打包阶段先按同一判据拦，别让坏 frontmatter 进包。
 */
function frontmatterDescription(text) {
  const block = frontmatterBlock(text);
  if (!block) return null;
  const line = /^description:\s*(\S.*)$/m.exec(block);
  return line ? line[1].trim() : null;
}

/** 与内核的技能名规则一致（`manage.rs::is_kebab_case`）。 */
function isKebabCase(name) {
  return /^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(name);
}

/**
 * 核心判据校验：镜像仓 CI 与发布快照共用同一套（设计稿 §2.2 第 4 步、
 * §5.2）。任一条不过都给出可操作的失败原因。
 */
function validateBundle(dir) {
  const version = readJson(join(dir, 'pstack-version.json'), 'pstack-version.json');
  const manifest = readJson(join(dir, 'pstack-manifest.json'), 'pstack-manifest.json');

  // 1. contentSha256 必须能从内容层重算出来（证明「发的是镜像仓那一版」）。
  const layer = computeContentLayer(dir);
  if (layer.contentSha256 !== version.contentSha256) {
    fail(
      `contentSha256 不符：重算 ${layer.contentSha256}，镜像仓记录 ${version.contentSha256}；内容层已被改动或镜像仓版本记录过期`,
    );
  }
  if (layer.fileCount !== version.fileCount || layer.bytes !== version.bytes) {
    fail(
      `内容层规模不符：重算 ${layer.fileCount} 个文件 / ${layer.bytes} 字节，镜像仓记录 ${version.fileCount} / ${version.bytes}`,
    );
  }

  // 2. 技能清单与目录一致，且包内 name 唯一、frontmatter 可用。
  const skillDirs = readdirSync(join(dir, 'skills'), { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && !entry.name.startsWith('.'))
    .map((entry) => entry.name)
    .sort();
  const listed = Array.isArray(manifest.skills) ? manifest.skills : [];
  if (listed.length !== skillDirs.length) {
    fail(`pstack-manifest.json 列 ${listed.length} 条技能，skills/ 下有 ${skillDirs.length} 个目录`);
  }
  const names = new Set();
  for (const skill of listed) {
    const name = String(skill.name ?? '');
    if (names.has(name)) fail(`pstack-manifest.json 内技能名重复：${name}`);
    names.add(name);
    if (skill.path !== `skills/${name}`) fail(`pstack-manifest.json 的 path 与 name 不一致：${name}`);
    if (!skillDirs.includes(name)) fail(`pstack-manifest.json 列出的技能 ${name} 在 skills/ 下不存在`);
    const skillMd = join(dir, 'skills', name, 'SKILL.md');
    if (!existsSync(skillMd)) fail(`技能 ${name} 缺 SKILL.md`);
    const text = readFileSync(skillMd, 'utf8');
    const actual = frontmatterName(text);
    if (actual !== name) fail(`技能 ${name} 的 frontmatter name 是 ${actual ?? '(缺失)'}，与目录名不一致`);
    if (!isKebabCase(actual)) fail(`技能 ${name} 的 frontmatter name 不是 kebab-case：${actual}`);
    if (!frontmatterDescription(text)) fail(`技能 ${name} 的 frontmatter 缺 description；存储层会跳过它`);
  }

  // 3. 适配层：丢了等于映射失效。
  const adapterMd = join(dir, 'skills', ADAPTER, 'SKILL.md');
  if (!existsSync(adapterMd)) fail(`缺少适配层 skills/${ADAPTER}/SKILL.md`);
  if (frontmatterName(readFileSync(adapterMd, 'utf8')) !== ADAPTER) {
    fail(`适配层 frontmatter name 不是 ${ADAPTER}`);
  }

  // 4. 许可必须随包。
  if (!existsSync(join(dir, 'LICENSE'))) fail('缺少 LICENSE');

  // 5. 禁用目录不能出现。
  for (const banned of BANNED_PATHS) {
    if (existsSync(join(dir, banned))) fail(`内容树里出现了禁用路径 ${banned}`);
  }

  // 6. 体积与文件数预算。
  const files = walkFiles(dir);
  let bytes = 0;
  for (const rel of files) bytes += statSync(join(dir, rel)).size;
  if (bytes > MAX_BYTES) fail(`内容树 ${bytes} 字节，超过 1.5 MB 预算`);
  if (files.length > MAX_FILES) fail(`内容树 ${files.length} 个文件，超过 400 个的预算`);

  return { version, manifest, files: files.filter((rel) => rel !== bundleManifestName) };
}

function describeContent(manifest, version) {
  return `${manifest.skills.length} 条技能 / 内容层 ${version.fileCount} 个文件 ${version.bytes} 字节`;
}

function git(args, cwd) {
  return execFileSync('git', args, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
}

/** 准备一份可读的镜像内容目录，返回 { dir, cleanup, mirrorTag, mirrorCommit }。 */
function sourceContent() {
  const tag = process.env.PSTACK_BUNDLE_TAG?.trim();
  const localDir = process.env.PSTACK_BUNDLE_DIR?.trim();
  if (tag && localDir) fail('PSTACK_BUNDLE_TAG 与 PSTACK_BUNDLE_DIR 只能设一个');

  if (localDir) {    const dir = resolve(localDir);
    if (!existsSync(join(dir, 'pstack-version.json'))) {
      fail(`PSTACK_BUNDLE_DIR=${dir} 不是镜像仓 checkout（缺 pstack-version.json）`);
    }
    const head = git(['rev-parse', 'HEAD'], dir);
    const tags = git(['tag', '--points-at', 'HEAD'], dir)
      .split('\n')
      .map((line) => line.trim())
      .filter((line) => line.startsWith('mirror/'));
    return { dir, cleanup: () => {}, mirrorTag: tags[0] ?? `mirror/HEAD-${head.slice(0, 7)}`, mirrorCommit: head };
  }

  // CI 不允许靠硬编码兜底：发布/CI 的 tag 必须由 workflow 显式解析并传入，
  // 否则「今天绿的检查」与「明天打出来的安装包」可能不是同一个镜像版本。
  if (!tag && /^(1|true)$/i.test(process.env.CI ?? '')) {
    fail('CI 环境必须显式设置 PSTACK_BUNDLE_TAG（或 PSTACK_BUNDLE_DIR）；禁止静默回退 DEFAULT_TAG，请由 workflow 解析并传入同一个 tag');
  }
  const wanted = tag || DEFAULT_TAG;
  const parent = mkdtempSync(join(tmpdir(), 'dsh-pstack-bundle-'));
  const dir = join(parent, 'mirror');
  try {
    execFileSync(
      'git',
      [
        '-c',
        'core.autocrlf=false',
        '-c',
        'core.eol=lf',
        'clone',
        '--quiet',
        '--depth',
        '1',
        '--branch',
        wanted,
        '--single-branch',
        MIRROR_URL,
        dir,
      ],
      { stdio: ['ignore', 'pipe', 'pipe'] },
    );
  } catch (error) {
    rmSync(parent, { recursive: true, force: true });
    fail(`从 ${MIRROR_URL} 取 tag ${wanted} 失败：${error.stderr?.toString().trim() || error.message}`);
  }
  const head = git(['rev-parse', 'HEAD'], dir);
  return {
    dir,
    cleanup: () => rmSync(parent, { recursive: true, force: true }),
    mirrorTag: wanted,
    mirrorCommit: head,
  };
}

if (checkMode) {
  if (!existsSync(outputBase)) {
    fail(`内置快照目录不存在（${outputBase}）；先执行 npm run prep:pstack`);
  }
  const bundleManifest = readJson(join(outputBase, bundleManifestName), bundleManifestName);
  if (bundleManifest.mirrorUrl !== MIRROR_URL) {
    fail(`bundle-manifest.json 的 mirrorUrl 是 ${bundleManifest.mirrorUrl}，应为 ${MIRROR_URL}`);
  }
  if (!/^[0-9a-f]{40}$/.test(String(bundleManifest.mirrorCommit ?? ''))) {
    fail(`bundle-manifest.json 的 mirrorCommit 不是 40 位 hex：${bundleManifest.mirrorCommit}`);
  }
  if (!/^mirror\/v\d+\.\d+\.\d+-[0-9a-f]{7}$/.test(String(bundleManifest.mirrorTag ?? ''))) {
    fail(`bundle-manifest.json 的 mirrorTag 形状不对：${bundleManifest.mirrorTag}`);
  }
  if (!/^[0-9a-f]{40}$/.test(String(bundleManifest.pstackCommit ?? ''))) {
    fail(`bundle-manifest.json 的 pstackCommit 不是 40 位 hex：${bundleManifest.pstackCommit}`);
  }
  if (String(bundleManifest.mirrorTag).slice(-7) !== String(bundleManifest.pstackCommit).slice(0, 7)) {
    fail(`bundle-manifest.json 的 mirrorTag 后缀与 pstackCommit 不一致：${bundleManifest.mirrorTag} / ${bundleManifest.pstackCommit}`);
  }
  if (!Array.isArray(bundleManifest.files) || bundleManifest.files.length === 0) {
    fail('bundle-manifest.json 没有逐文件清单；重新执行 npm run prep:pstack');
  }
  const { version, files } = validateBundle(outputBase);
  if (bundleManifest.contentSha256 !== version.contentSha256) {
    fail(`bundle-manifest.json 的 contentSha256 与 pstack-version.json 不一致`);
  }
  if (bundleManifest.pstackVersion !== version.upstreamVersion) {
    fail(`bundle-manifest.json 的 pstackVersion 与 pstack-version.json 不一致`);
  }
  // 逐文件：清单里的都在且摘要一致，磁盘上也没有清单外的文件。
  const listed = new Map(bundleManifest.files.map((file) => [file.path, file.sha256]));
  for (const file of bundleManifest.files) {
    const target = join(outputBase, file.path);
    if (!existsSync(target)) fail(`资源 ${file.path} 缺失；重新执行 npm run prep:pstack`);
    const digest = sha256File(target);
    if (digest !== file.sha256) {
      fail(`资源 ${file.path} 与清单摘要不一致（有 ${digest}，清单记 ${file.sha256}）；内容被篡改或未重新生成`);
    }
  }
  for (const rel of files) {
    if (!listed.has(rel)) fail(`资源目录里有清单外的文件 ${rel}；重新执行 npm run prep:pstack`);
  }
  if (bundleManifest.files.length !== files.length) {
    fail(`清单列 ${bundleManifest.files.length} 个文件，资源目录有 ${files.length} 个`);
  }
  console.log(
    `pstack 内置快照校验通过（${bundleManifest.mirrorTag} / ${bundleManifest.mirrorCommit.slice(0, 7)}，` +
      `${files.length} 个文件，contentSha256=${version.contentSha256.slice(0, 12)}…）`,
  );
} else {
  const { dir, cleanup, mirrorTag, mirrorCommit } = sourceContent();
  try {
    const { version, manifest } = validateBundle(dir);
    if (/^mirror\/HEAD-/.test(mirrorTag)) {
      fail(
        `本地 checkout 缺少 mirror/v 标签，无法确定内置 tag（当前 ${mirrorTag}）；先给 checkout 打 tag 或改用 PSTACK_BUNDLE_TAG`,
      );
    }
    if (mirrorTag.slice(-7) !== version.upstreamCommit.slice(0, 7)) {
      fail(`内置 tag 的后缀与 pstackCommit 不一致：${mirrorTag} / ${version.upstreamCommit}`);
    }
    const pointed = git(['rev-parse', `${mirrorTag}^{commit}`], dir);
    if (pointed !== mirrorCommit) {
      fail(`tag ${mirrorTag} 指向 ${pointed}，与 mirrorCommit ${mirrorCommit} 不一致`);
    }
    rmSync(outputBase, { recursive: true, force: true });
    mkdirSync(outputBase, { recursive: true });
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (EXCLUDED_DIRS.includes(entry.name)) continue;
      // 只拷镜像仓的交付内容（skills/agents/docs/两份清单/README/LICENSE/plugin.json
      // /.cursor-plugin/.gitignore），顺带挡住 tag 里多出来的临时目录。
      cpSync(join(dir, entry.name), join(outputBase, entry.name), { recursive: true });
    }
    const files = walkFiles(outputBase).map((rel) => ({
      path: rel,
      sha256: sha256File(join(outputBase, rel)),
      bytes: statSync(join(outputBase, rel)).size,
    }));
    const bundleManifest = {
      mirrorUrl: MIRROR_URL,
      mirrorTag,
      mirrorCommit,
      pstackVersion: version.upstreamVersion,
      pstackCommit: version.upstreamCommit,
      contentSha256: version.contentSha256,
      fileCount: version.fileCount,
      contentBytes: version.bytes,
      bundleFileCount: files.length,
      files,
    };
    writeFileSync(join(outputBase, bundleManifestName), `${JSON.stringify(bundleManifest, null, 2)}\n`);
    // 写完立刻按发布判据自检一次：生成阶段就把「装进安装包的东西不合格」
    // 挡在构建前面，而不是等到 check 阶段。
    validateBundle(outputBase);
    console.log(
      `pstack 内置快照已生成（${mirrorTag} / ${mirrorCommit.slice(0, 7)}，${describeContent(manifest, version)}，` +
        `资源 ${files.length} 个文件）`,
    );
  } finally {
    cleanup();
  }
}
