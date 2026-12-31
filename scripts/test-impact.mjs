#!/usr/bin/env node
/**
 * 按变更范围计算测试与检查计划（dsh-xlink 的按需 / 增量门禁入口）。
 *
 * 本地 `npm run test:changed` 与 `.github/workflows/desktop-ci.yml` 共用这一份映射：
 *   - 默认计算相对 origin/main 的变更（merge-base + 已提交 / 未提交 / 未跟踪）；
 *   - `--files a,b,c` 显式指定文件，不查 git；
 *   - `--base <ref>` 指定比较基准；空字符串或全 0 SHA 视为 `HEAD^`；
 *     无法解析时回退全文件范围并打印警告，不静默跳过；
 *     `:full` 显式选择全文件范围（CI 缺少已验收基准时使用）；
 *   - `--plan` 只打印计划，不执行任何会写仓库或联网的命令；
 *   - `--json` 输出结构化 `{ base, changedFiles, commands, groups }`（同样只计划）；
 *   - `--group js|rust|windows|all` 选择执行组，本地默认 all；
 *   - `--lint` 给 rust 组额外加 Clippy（本地默认不加）；
 *   - `--full-rust-tests` 强制跑完整 Rust --lib 单测（CI 用；本地默认只跑
 *     变更模块的相关测试）；
 *   - `--incremental` 给 cargo 开增量编译（改 Rust 代码后的重编译 130s → 约
 *     36s，代价是 target/debug/incremental 缓存约 6.5GB）；
 *   - `--github-output` 向 GITHUB_OUTPUT 追加 js/rust 布尔输出，只打印摘要不执行。
 *
 * 发布前的 `npm run check` 与 desktop-release.yml 仍是完整全量门禁；本脚本不替代它们。
 */
import { execFileSync, spawnSync } from 'node:child_process';
import { appendFileSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, extname, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');

const ROOT_CONFIG_FILES = new Set(['package.json', 'pnpm-lock.yaml', 'pnpm-workspace.yaml']);

const BUILTIN_PLUGIN_IDS_FALLBACK = [
  'shell-navigation',
  'hook-analysis',
  'account-switch',
  'side-chat-preset',
  'antigravity-native',
  'openai-oauth',
  'ponytail',
  'memory',
  'official-chat',
  'side-chat',
  'openai-keys',
  'prompt-suggestion',
];

const PREP_FRONTEND_DIST = 'scripts/prepare-frontend-dist.mjs';
const PREP_BUILTIN = 'scripts/prepare-builtin-plugins.mjs';
const PREP_PSTACK = 'scripts/prepare-pstack-bundle.mjs';

const CODE_EXTENSIONS = new Set([
  '.js',
  '.mjs',
  '.cjs',
  '.jsx',
  '.ts',
  '.tsx',
  '.vue',
]);

export function toPosix(path) {
  return String(path).split(sep).join('/').replace(/\\/g, '/');
}

function normalizeChangedPath(path) {
  return toPosix(path).replace(/^\.\//, '').trim();
}

export function normalizeFileList(files) {
  const out = [];
  const seen = new Set();
  for (const item of files) {
    const value = normalizeChangedPath(item);
    if (!value || seen.has(value)) continue;
    seen.add(value);
    out.push(value);
  }
  return out;
}

// ---------------------------------------------------------------------------
// git 变更范围
// ---------------------------------------------------------------------------

function git(root, args) {
  try {
    return execFileSync('git', args, {
      cwd: root,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
    });
  } catch {
    return null;
  }
}

function gitLines(root, args) {
  const out = git(root, args);
  if (out === null) return null;
  return out
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

function allRepoFiles(root) {
  const tracked = gitLines(root, ['ls-files']);
  const untracked = gitLines(root, ['ls-files', '--others', '--exclude-standard']);
  if (tracked === null || untracked === null) {
    throw new Error('无法枚举仓库文件（git ls-files 失败）；没有可用的回退文件列表');
  }
  return normalizeFileList([...tracked, ...untracked]);
}

function fullScope(root, base, warning) {
  return { base, changedFiles: allRepoFiles(root), warning };
}

/**
 * 计算变更文件列表。
 * @param {{ root?: string, baseRef?: string|null, files?: string[]|null }} options
 *   baseRef === undefined 表示默认基准（origin/main，缺失时 HEAD）；
 *   files 非 null 表示显式文件列表，不调用 git。
 */
export function resolveChangedFiles({ root = ROOT, baseRef, files = null } = {}) {
  if (files !== null && files !== undefined) {
    return { base: null, changedFiles: normalizeFileList(files), warning: null };
  }

  if (baseRef === ':full') return fullScope(root, ':full', null);

  const explicit = baseRef !== undefined && baseRef !== null;
  let label = explicit ? String(baseRef) : 'origin/main';
  let commit = null;

  if (!explicit) {
    commit = gitLines(root, ['rev-parse', '--verify', 'origin/main^{commit}'])?.[0] ?? null;
    if (!commit) {
      label = 'HEAD';
      commit = gitLines(root, ['rev-parse', '--verify', 'HEAD^{commit}'])?.[0] ?? null;
    }
  } else {
    if (label === '' || /^0+$/.test(label)) label = 'HEAD^';
    commit = gitLines(root, ['rev-parse', '--verify', `${label}^{commit}`])?.[0] ?? null;
    if (!commit) {
      return fullScope(root, label, `无法解析比较基准 ${label}，回退为全文件范围`);
    }
  }

  if (!commit) {
    return fullScope(root, label, `无法解析比较基准 ${label}，回退为全文件范围`);
  }

  const mergeBase = gitLines(root, ['merge-base', commit, 'HEAD'])?.[0] ?? null;
  if (!mergeBase) {
    return fullScope(root, label, `无法计算 ${label} 与 HEAD 的 merge-base，回退为全文件范围`);
  }

  const diff = gitLines(root, ['diff', '--name-only', '--no-renames', mergeBase]);
  if (diff === null) {
    return fullScope(root, label, '无法读取 git diff，回退为全文件范围');
  }
  const untracked = gitLines(root, ['ls-files', '--others', '--exclude-standard']);
  if (untracked === null) {
    throw new Error('无法枚举未跟踪文件（git ls-files 失败）');
  }
  return { base: label, changedFiles: normalizeFileList([...diff, ...untracked]), warning: null };
}

// ---------------------------------------------------------------------------
// JavaScript / Vue 源码词法扫描
// ---------------------------------------------------------------------------

function decodeEscape(ch) {
  switch (ch) {
    case 'n':
      return '\n';
    case 'r':
      return '\r';
    case 't':
      return '\t';
    case 'b':
      return '\b';
    case 'f':
      return '\f';
    case 'v':
      return '\v';
    default:
      return ch;
  }
}

const REGEX_PRECEDING_CHARS = new Set([
  '',
  '=',
  '(',
  '[',
  '{',
  ',',
  ';',
  ':',
  '!',
  '&',
  '|',
  '?',
  '+',
  '-',
  '*',
  '%',
  '~',
  '^',
  '<',
  '>',
  '\n',
]);

const REGEX_PRECEDING_WORDS = new Set([
  'return',
  'typeof',
  'instanceof',
  'in',
  'of',
  'new',
  'delete',
  'void',
  'throw',
  'case',
  'do',
  'else',
  'yield',
  'await',
]);

/**
 * 提取源码里的字符串字面量、无插值模板字面量，以及插值模板的静态前缀。
 * 模板 `${...}` 里的表达式会被继续扫描（其中也可能含有字符串或嵌套模板）。
 */
export function scanCode(code) {
  const literals = [];
  const prefixes = [];
  let i = 0;
  let prevChar = '';
  let prevWord = '';

  function recordLiteral(value) {
    if (value) literals.push(value);
  }

  function readString(quote) {
    i += 1;
    let value = '';
    while (i < code.length) {
      const ch = code[i++];
      if (ch === '\\') {
        if (i >= code.length) break;
        value += decodeEscape(code[i++]);
        continue;
      }
      if (ch === quote) break;
      value += ch;
    }
    return value;
  }

  function skipLineComment() {
    i += 2;
    while (i < code.length && code[i] !== '\n') i += 1;
  }

  function skipBlockComment() {
    i += 2;
    while (i < code.length && !(code[i] === '*' && code[i + 1] === '/')) i += 1;
    if (i < code.length) i += 2;
  }

  function skipRegex() {
    i += 1;
    let inClass = false;
    while (i < code.length) {
      const ch = code[i++];
      if (ch === '\\') {
        i += 1;
        continue;
      }
      if (ch === '[') {
        inClass = true;
        continue;
      }
      if (ch === ']') {
        inClass = false;
        continue;
      }
      if (ch === '\n') break;
      if (ch === '/' && !inClass) {
        while (i < code.length && /[a-z]/i.test(code[i])) i += 1;
        break;
      }
    }
  }

  function readTemplate() {
    i += 1; // skip `
    let chunk = '';
    let hasInterpolation = false;
    let firstChunk = true;
    while (i < code.length) {
      const ch = code[i++];
      if (ch === '\\') {
        if (i < code.length) chunk += decodeEscape(code[i++]);
        continue;
      }
      if (ch === '`') {
        if (!hasInterpolation) recordLiteral(chunk);
        return;
      }
      if (ch === '$' && code[i] === '{') {
        i += 1;
        if (firstChunk) {
          if (chunk) prefixes.push(chunk);
          firstChunk = false;
        }
        hasInterpolation = true;
        chunk = '';
        scanTemplateExpression();
        continue;
      }
      chunk += ch;
    }
  }

  function scanTemplateExpression() {
    let depth = 1;
    while (i < code.length && depth > 0) {
      const ch = code[i];
      if (ch === '/' && code[i + 1] === '/') {
        skipLineComment();
        continue;
      }
      if (ch === '/' && code[i + 1] === '*') {
        skipBlockComment();
        continue;
      }
      if (ch === "'" || ch === '"') {
        recordLiteral(readString(ch));
        continue;
      }
      if (ch === '`') {
        readTemplate();
        continue;
      }
      if (ch === '{') {
        depth += 1;
        i += 1;
        continue;
      }
      if (ch === '}') {
        depth -= 1;
        i += 1;
        continue;
      }
      i += 1;
    }
  }

  while (i < code.length) {
    const ch = code[i];
    if (ch === '/' && code[i + 1] === '/') {
      skipLineComment();
      continue;
    }
    if (ch === '/' && code[i + 1] === '*') {
      skipBlockComment();
      continue;
    }
    if (ch === "'" || ch === '"') {
      recordLiteral(readString(ch));
      prevChar = ch;
      prevWord = '';
      continue;
    }
    if (ch === '`') {
      readTemplate();
      prevChar = '`';
      prevWord = '';
      continue;
    }
    if (ch === '/') {
      const isRegex =
        REGEX_PRECEDING_CHARS.has(prevChar) || REGEX_PRECEDING_WORDS.has(prevWord) || prevChar === '';
      if (isRegex) {
        skipRegex();
        prevChar = '/';
        prevWord = '';
        continue;
      }
    }
    if (/[A-Za-z_$]/.test(ch)) {
      let j = i + 1;
      while (j < code.length && /[A-Za-z0-9_$]/.test(code[j])) j += 1;
      prevWord = code.slice(i, j);
      prevChar = code[j - 1];
      i = j;
      continue;
    }
    if (!/\s/.test(ch)) {
      prevChar = ch;
      prevWord = '';
    } else if (ch === '\n') {
      prevChar = '\n';
    }
    i += 1;
  }

  return { literals, prefixes };
}

const IMPORT_PATTERNS = [
  /\bfrom\s*(['"`])([^'"`$]+)\1/g,
  /\bimport\s*(['"`])([^'"`$]+)\1/g,
  /\bimport\s*\(\s*(['"`])([^'"`$]+)\1\s*\)/g,
  /\brequire\s*\(\s*(['"`])([^'"`$]+)\1\s*\)/g,
];

function scriptBlocksOfVue(source) {
  const out = [];
  for (const match of source.matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/gi)) {
    out.push(match[1]);
  }
  return out.join('\n');
}

function resolveImportFile(root, fromRel, specifier) {
  if (!specifier.startsWith('.')) return null;
  const clean = specifier.split(/[?#]/)[0];
  if (!clean) return null;
  const baseAbs = resolve(root, dirname(fromRel), clean);
  const candidates = [
    baseAbs,
    ...['.js', '.mjs', '.cjs', '.json', '.vue', '.jsx', '.ts', '.tsx'].map((ext) => baseAbs + ext),
    ...['.js', '.mjs', '.cjs', '.json', '.vue'].map((ext) => join(baseAbs, `index${ext}`)),
  ];
  for (const candidate of candidates) {
    if (!existsSync(candidate)) continue;
    try {
      if (!statSync(candidate).isFile()) continue;
    } catch {
      continue;
    }
    const rel = toPosix(relative(root, candidate));
    if (!rel || rel.startsWith('..') || rel.startsWith('node_modules/')) continue;
    return rel;
  }
  return null;
}

function getFileInfo(root, rel, cache) {
  if (cache.has(rel)) return cache.get(rel);
  const abs = join(root, rel);
  let text = '';
  try {
    text = readFileSync(abs, 'utf8');
  } catch {
    const empty = { literals: [], prefixes: [], imports: [], text: '' };
    cache.set(rel, empty);
    return empty;
  }
  const ext = extname(rel).toLowerCase();
  const code = ext === '.vue' ? scriptBlocksOfVue(text) : text;
  const scanned = scanCode(code);
  const literalSet = new Set(scanned.literals);
  const importSpecifiers = new Set();
  for (const pattern of IMPORT_PATTERNS) {
    pattern.lastIndex = 0;
    for (const match of code.matchAll(pattern)) {
      const spec = match[2];
      // 注释里的 import 不会进入词法字面量集合；只认真实字符串字面量。
      if (literalSet.has(spec)) importSpecifiers.add(spec);
    }
  }
  const imports = [];
  const seenImports = new Set();
  for (const spec of importSpecifiers) {
    const resolvedRel = resolveImportFile(root, rel, spec);
    if (!resolvedRel || seenImports.has(resolvedRel)) continue;
    seenImports.add(resolvedRel);
    imports.push(resolvedRel);
  }
  const info = {
    literals: [...literalSet],
    prefixes: [...new Set(scanned.prefixes)],
    imports,
    text,
  };
  cache.set(rel, info);
  return info;
}

const SKIP_PATH_PREFIXES = [
  'node_modules/',
  '.git/',
  'src-tauri/target/',
  'ui/dist/',
  'src-tauri/gen/schemas/',
];

function isSkippedRel(rel) {
  if (!rel || rel === '.') return true;
  if (rel.startsWith('..')) return true;
  return SKIP_PREFIXES.some((prefix) => rel === prefix.slice(0, -1) || rel.startsWith(prefix));
}
const SKIP_PREFIXES = SKIP_PATH_PREFIXES;

function addLiteralDependency(value, isPrefix, sourceRel, root, deps) {
  if (typeof value !== 'string' || !value || value.length > 240) return;
  if (/[\s\u0000]/.test(value)) return;
  if (
    value.startsWith('node:') ||
    value.startsWith('data:') ||
    value.startsWith('http://') ||
    value.startsWith('https://') ||
    value.startsWith('file:') ||
    value.startsWith('#') ||
    value.startsWith('@')
  ) {
    return;
  }
  let raw = value.replace(/\\/g, '/');
  if (raw.includes('://')) return;
  raw = raw.split(/[?#]/)[0];
  if (!raw) return;
  if (raw === '.' || raw === '..' || raw === './' || raw === '../' || raw === '/') {
    if (!(isPrefix && value.endsWith('/'))) return;
  }
  if (raw.startsWith('/') || /^[A-Za-z]:\//.test(raw)) return;

  const hasSlash = raw.includes('/');
  const hasExt = /\.[A-Za-z0-9]{1,8}$/.test(raw);
  const globIndex = raw.search(/[*?[\]{}]/);
  if (!hasSlash && !hasExt && globIndex < 0) return;

  const prefixMatch = Boolean(isPrefix && !value.endsWith('/'));
  let target = raw;
  if (globIndex >= 0) {
    const before = raw.slice(0, globIndex);
    const slash = before.lastIndexOf('/');
    if (slash >= 0) target = before.slice(0, slash + 1);
    else if (before) target = before;
    else return;
  }
  const trailingSlash = target.endsWith('/');
  const trimmed = trailingSlash ? target.slice(0, -1) : target;
  if (!trimmed || trimmed === '.' || trimmed === './') return;
  if (trimmed === '..' || trimmed === '../') {
    if (!isPrefix) return;
  }

  const bases = [join(root, dirname(sourceRel))];
  // 根相对写法（如 readFileSync('ui/src/...')）至少带一个目录中的分隔符；
  // 裸文件名按相对测试目录解析，避免把临时夹具里写的 'package.json' 误判成
  // 仓库根清单；单段目录后缀（如比较字符串 'plugins/'）也不当作根依赖。
  if (trimmed.includes('/') && !raw.startsWith('./') && !raw.startsWith('../')) bases.push(root);

  const seenHere = new Set();
  for (const base of bases) {
    const absTarget = resolve(base, target);
    const rel = toPosix(relative(root, absTarget));
    if (isSkippedRel(rel) || seenHere.has(rel)) continue;
    seenHere.add(rel);
    deps.addDependency(rel, prefixMatch);
  }
}

function createDependencySet() {
  const paths = new Set();
  const prefixes = new Set();
  return {
    paths,
    prefixes,
    addDependency(rel, prefixOnly = false) {
      if (prefixOnly) prefixes.add(rel);
      else paths.add(rel);
    },
    matches(changedFile) {
      if (prefixes.size) {
        for (const prefix of prefixes) {
          if (changedFile.startsWith(prefix)) return true;
        }
      }
      for (const dep of paths) {
        if (changedFile === dep || changedFile.startsWith(`${dep}/`)) return true;
      }
      return false;
    },
  };
}

const FIXTURE_RUNNER_MODULE = 'scripts/lib/rust-fixture-runner.mjs';
const FIXTURE_REFERENCE = /runRustFixture(?:Payload|Cases)?\b|build:protocol-fixture/;
// readShellSource('x.rs') 按文件名在 src-tauri/src 下递归找真实文件；静态扫描看不到这种解析。
const SHELL_SOURCE_MODULE = 'scripts/lib/shell-source.mjs';
// 映射工具自身的字面量是路径规则表，不是测试运行期读取的依赖；对它的依赖由
// 文件 import 边（test-impact.test.mjs 导入 test-impact.mjs）表达。
const LITERAL_SCAN_EXEMPT = new Set(['scripts/test-impact.mjs']);

export function buildTestDependencies(root, testRel, cache) {
  const deps = createDependencySet();
  let needsFixture = false;
  const visited = new Set();

  function visit(rel) {
    if (visited.has(rel)) return;
    visited.add(rel);
    deps.addDependency(rel, false);
    if (rel === SHELL_SOURCE_MODULE) {
      deps.addDependency('src-tauri/src/', true);
    }
    const info = getFileInfo(root, rel, cache);
    if (!LITERAL_SCAN_EXEMPT.has(rel)) {
      for (const literal of info.literals) {
        addLiteralDependency(literal, false, rel, root, deps);
      }
      for (const prefix of info.prefixes) {
        addLiteralDependency(prefix, true, rel, root, deps);
      }
    }
    if (
      !LITERAL_SCAN_EXEMPT.has(rel) &&
      (rel === FIXTURE_RUNNER_MODULE || FIXTURE_REFERENCE.test(info.text))
    ) {
      needsFixture = true;
    }
    const ext = extname(rel).toLowerCase();
    if (CODE_EXTENSIONS.has(ext)) {
      for (const imported of info.imports) visit(imported);
    }
  }

  visit(testRel);
  return { deps, needsFixture };
}

// ---------------------------------------------------------------------------
// 测试文件索引
// ---------------------------------------------------------------------------

function walkTestFiles(dirAbs, predicate, out = []) {
  let entries;
  try {
    entries = readdirSync(dirAbs, { withFileTypes: true });
  } catch {
    return out;
  }
  for (const entry of entries) {
    const full = join(dirAbs, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === 'node_modules') continue;
      walkTestFiles(full, predicate, out);
    } else if (predicate(entry.name, full)) {
      out.push(full);
    }
  }
  return out;
}

/** 返回仓库里的测试文件分类（仓库相对路径，已排序）。 */
export function listTestFiles(root = ROOT) {
  const toRel = (files) => files.map((abs) => toPosix(relative(root, abs))).sort();
  const ui = toRel(
    walkTestFiles(join(root, 'ui', 'test'), (name) => name.endsWith('.test.js')),
  );
  const scripts = toRel(
    walkTestFiles(
      join(root, 'scripts'),
      (name) => name.endsWith('.test.mjs'),
    ).filter((abs) => toPosix(relative(join(root, 'scripts'), abs)).split('/').length === 1),
  );
  const plugins = [];
  try {
    for (const entry of readdirSync(join(root, 'plugins'), { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      const testDir = join(root, 'plugins', entry.name, 'test');
      plugins.push(...walkTestFiles(testDir, (name) => name.endsWith('.test.mjs')));
    }
  } catch {
    // plugins 目录不存在时保持空索引。
  }
  const probe = [];
  try {
    for (const entry of readdirSync(join(root, 'src-tauri', 'examples'), { withFileTypes: true })) {
      if (entry.isFile() && entry.name.endsWith('.test.mjs')) {
        probe.push(join(root, 'src-tauri', 'examples', entry.name));
      }
    }
  } catch {
    // examples 目录不存在时保持空索引。
  }
  const website = existsSync(join(root, 'website', 'site.test.mjs'))
    ? [join(root, 'website', 'site.test.mjs')]
    : [];
  const smoke = existsSync(join(root, 'scripts', 'smoke-pullstring.mjs'))
    ? [join(root, 'scripts', 'smoke-pullstring.mjs')]
    : [];
  return {
    ui,
    scripts,
    smoke: toRel(smoke),
    plugins: toRel(plugins),
    probe: toRel(probe),
    website: toRel(website),
  };
}

// ---------------------------------------------------------------------------
// 变更分类
// ---------------------------------------------------------------------------

function builtinPluginIds(root) {
  try {
    const source = readFileSync(join(root, PREP_BUILTIN), 'utf8');
    const block = source.match(/const BUILTINS = \[([\s\S]*?)\n\];/)?.[1] ?? '';
    const ids = [...block.matchAll(/id:\s*['"]([^'"]+)['"]/g)].map((match) => match[1]);
    if (ids.length) return ids;
  } catch {
    // 回退到当前已知内置插件表。
  }
  return BUILTIN_PLUGIN_IDS_FALLBACK;
}

export function isBuiltinPluginSource(file, root = ROOT, builtinIds = builtinPluginIds(root)) {
  if (file.startsWith('plugins/')) {
    const parts = file.split('/');
    if (parts.length < 3) return false;
    const id = parts[1];
    if (!builtinIds.includes(id)) return false;
    if (parts.slice(2).join('/').startsWith('test/')) return false;
    return true;
  }
  if (file === PREP_BUILTIN) return true;
  return false;
}

export function isPstackRelated(file) {
  if (file === PREP_PSTACK) return true;
  if (file.startsWith('docs/') || file.endsWith('.md')) return false;
  if (file.startsWith('src-tauri/src/skills/')) return true;
  if (file.startsWith('ui/src/skills/')) return true;
  if (file.startsWith('ui/test/skills') || file.startsWith('ui/test/skill')) return true;
  if (file === 'src-tauri/tauri.conf.json') return true;
  if (basename(file).includes('pstack')) return true;
  if (file === 'scripts/side-chat-p0-probe.mjs') return false;
  return false;
}

function isRustSourceFile(file) {
  return file.endsWith('.rs');
}

function isGlobalRustInput(file) {
  return (
    file === 'src-tauri/Cargo.toml' ||
    file === 'src-tauri/Cargo.lock' ||
    file === 'src-tauri/build.rs' ||
    file === 'rust-toolchain.toml' ||
    /^src-tauri\/tauri(\.[^/]+)?\.conf\.json$/.test(file) ||
    file.startsWith('src-tauri/capabilities/') ||
    file.startsWith('src-tauri/permissions/') ||
    file === 'src-tauri/src/lib.rs' ||
    file === 'src-tauri/src/main.rs'
  );
}

function isProtocolFixtureInput(file) {
  return (
    file.startsWith('src-tauri/protocol-fixture/') ||
    file === 'src-tauri/examples/p1_protocol_fixture.rs'
  );
}

function isCodeRelated(file) {
  return file.startsWith('src-tauri/src/') || file.startsWith('ui/src/');
}

function isRustCompileRelated(file) {
  return (
    file.startsWith('src-tauri/src/') && (isRustSourceFile(file) || file === 'src-tauri/src/lib.rs') ||
    (file.startsWith('src-tauri/examples/') && file.endsWith('.rs')) ||
    file.startsWith('src-tauri/protocol-fixture/')
  );
}

function isCargoOrWorkflowRelated(file) {
  return (
    file === 'src-tauri/Cargo.toml' ||
    file === 'src-tauri/Cargo.lock' ||
    file === 'src-tauri/src/lib.rs' ||
    file === 'rust-toolchain.toml' ||
    file === 'package.json' ||
    file === 'pnpm-lock.yaml' ||
    file === 'pnpm-workspace.yaml' ||
    file.startsWith('.github/workflows/') ||
    /^src-tauri\/tauri(\.[^/]+)?\.conf\.json$/.test(file)
  );
}

function isUiBuildInput(file) {
  return (
    file.startsWith('ui/src/') ||
    file === 'ui/index.html' ||
    file.startsWith('ui/public/') ||
    file === 'vite.config.mjs' ||
    file === 'vite.config.js' ||
    file === 'vite.config.ts'
  );
}

// 会改变 UI 产物或产物守卫本身的输入：根配置（依赖、脚本）和预算脚本。
function isUiRebuildInput(file) {
  return (
    isUiBuildInput(file) ||
    ROOT_CONFIG_FILES.has(file) ||
    file === 'scripts/check-ui-bundle-budget.mjs'
  );
}

// ---------------------------------------------------------------------------
// 计划生成
// ---------------------------------------------------------------------------

function nodeCommand(id, scriptRel, extraArgs = []) {
  return {
    id,
    command: process.execPath,
    args: [scriptRel, ...extraArgs],
  };
}

function cargoCommand(id, args) {
  return { id, command: 'cargo', args };
}

function summarizeFiles(files, limit = 6) {
  if (!files.length) return '(无)';
  if (files.length <= limit) return files.join(', ');
  return `${files.slice(0, limit).join(', ')} 等 ${files.length} 个文件`;
}

function prepCommandsForRust({ changedFiles, fullRust, exists, root }) {
  const commands = [];
  const has = (rel) => {
    try {
      return exists(join(root, rel));
    } catch {
      return false;
    }
  };

  const frontendChanged = changedFiles.some(
    (file) => file === PREP_FRONTEND_DIST || isUiBuildInput(file) || /^src-tauri\/tauri(\.[^/]+)?\.conf\.json$/.test(file),
  );
  const builtinChanged = changedFiles.some((file) => isBuiltinPluginSource(file, root)) ||
    changedFiles.includes(PREP_BUILTIN);
  const pstackChanged = changedFiles.some((file) => isPstackRelated(file)) ||
    changedFiles.includes(PREP_PSTACK);

  if (fullRust || !has('ui/dist/index.html') || frontendChanged) {
    const reason = fullRust
      ? 'Rust 全量门禁：先生成前端产物前置'
      : frontendChanged
        ? `前端产物相关变更：${summarizeFiles(changedFiles.filter((file) => file === PREP_FRONTEND_DIST || isUiBuildInput(file) || /^src-tauri\/tauri(\.[^/]+)?\.conf\.json$/.test(file)))}`
        : `缺少 ui/dist/index.html：由 ${summarizeFiles(changedFiles)} 触发的 Rust 检查需要最小前端产物`;
    commands.push({ ...nodeCommand('prep-frontend-dist', PREP_FRONTEND_DIST), reason });
  }
  if (fullRust || !has('src-tauri/resources/builtin-plugins') || builtinChanged) {
    const reason = fullRust
      ? 'Rust 全量门禁：先生成内置插件资源前置'
      : builtinChanged
        ? `内置插件相关变更：${summarizeFiles(changedFiles.filter((file) => isBuiltinPluginSource(file, root) || file === PREP_BUILTIN))}`
        : `缺少 src-tauri/resources/builtin-plugins：由 ${summarizeFiles(changedFiles)} 触发的 Rust 检查需要资源产物`;
    commands.push({ ...nodeCommand('prep-builtin-rust', PREP_BUILTIN), reason });
  }
  if (fullRust || !has('src-tauri/resources/pstack') || pstackChanged) {
    const reason = fullRust
      ? 'Rust 全量门禁：先生成 pstack 内置快照前置'
      : pstackChanged
        ? `pstack 相关变更：${summarizeFiles(changedFiles.filter((file) => isPstackRelated(file) || file === PREP_PSTACK))}`
        : `缺少 src-tauri/resources/pstack：由 ${summarizeFiles(changedFiles)} 触发的 Rust 检查需要资源产物`;
    commands.push({ ...nodeCommand('prep-pstack-rust', PREP_PSTACK), reason });
  }
  return commands;
}

// `#[path = "子目录/x.rs"]` 会让模块链与目录链分叉（模块挂在外层，文件在里层），
// 目录前缀就不再是超集；仓库里所有 `#[path]` 都只写同目录文件名，出现跨目录写法时
// 退回全量而不是猜。
const nonLocalPathCache = new Map();
function hasNonLocalPathAttribute(root) {
  if (nonLocalPathCache.has(root)) return nonLocalPathCache.get(root);
  const found = walkTestFiles(join(root, 'src-tauri', 'src'), (name) => name.endsWith('.rs'))
    .some((file) => {
      const attributes = /#\s*\[\s*path\s*=\s*(?:r#*)?"([^"]+)"/g;
      for (const match of readFileSync(file, 'utf8').matchAll(attributes)) {
        if (/[\\/]/.test(match[1])) return true;
      }
      return false;
    });
  nonLocalPathCache.set(root, found);
  return found;
}

// 一个目录是不是 Rust 模块：有 mod.rs，或有同名的兄弟 .rs（2018 风格）。
function isRustModuleDir(root, segments) {
  const dir = segments.join('/');
  return (
    existsSync(join(root, 'src-tauri', 'src', `${dir}.rs`)) ||
    existsSync(join(root, 'src-tauri', 'src', dir, 'mod.rs'))
  );
}

// 从文件所在目录往上找最近的那个真模块目录：fixtures 这类普通子目录不是模块，
// 拿它当过滤词会一个测试都匹配不到（静默跳过），必须退到真正的模块目录。
function nearestRustModuleDir(root, segments) {
  for (let size = segments.length; size > 0; size -= 1) {
    const candidate = segments.slice(0, size);
    if (isRustModuleDir(root, candidate)) return candidate;
  }
  return null;
}

/**
 * 把变更的 Rust 源文件映射成「一定覆盖它自身测试」的模块前缀。
 *
 * 用目录链前缀（hooks/config.rs → hooks）而不是精确模块名：模块名与文件路径
 * 不是一一对应——`#[path]` 会把模块挂到别的文件上（lan_transfer/files_tests.rs
 * 的真实模块是 lan_transfer::files::files_tests）。按路径猜精确模块名会猜错，
 * 猜错的过滤器匹配不到任何测试，会静默跳过，比多跑危险得多。目录链前缀是
 * 真实模块路径的前缀，即超集：宁可多跑同目录的测试，也不能漏跑。
 *
 * 文件所在的目录不一定本身是模块（hooks/fixtures/ 只是数据目录），所以前缀
 * 取「最近的那个真模块目录」；找不到就退到更外层，找不到就回退全量。
 *
 * 返回 null 表示「圈不住」，调用方应回退完整 --lib 单测。
 */
function rustScopePrefixes(changedFiles, root) {
  if (hasNonLocalPathAttribute(root)) return null;
  const libSource = readFileSync(join(root, 'src-tauri', 'src', 'lib.rs'), 'utf8');
  const prefixes = new Set();
  for (const file of changedFiles) {
    if (!file.startsWith('src-tauri/src/')) return null;
    const segments = file.slice('src-tauri/src/'.length).split('/');
    const name = segments.pop();
    if (name === 'lib.rs' || name === 'main.rs') return null;
    if (segments.length === 0) {
      // crate 顶层文件：模块名就是文件名（lib.rs 里都是 `mod xxx;` 声明）。
      const module = name.replace(/\.rs$/, '');
      if (!new RegExp(`\\b(?:pub\\s+)?mod\\s+${module}\\b`).test(libSource)) return null;
      prefixes.add(module);
      continue;
    }
    const moduleDir = nearestRustModuleDir(root, segments);
    if (!moduleDir) return null;
    prefixes.add(moduleDir.join('::'));
  }
  return prefixes.size ? [...prefixes] : null;
}

function buildRustPlan({ changedFiles, group, lint, root, exists, fullRustTests = false }) {
  if (!changedFiles.length) return { commands: [], affected: false };
  const fullRust = changedFiles.some(isGlobalRustInput);
  const rustSourceChanges = changedFiles.filter((file) => file.startsWith('src-tauri/src/'));
  const examplesChanged = changedFiles.some(
    (file) => file.startsWith('src-tauri/examples/') && file.endsWith('.rs'),
  );
  const fixtureChanged = changedFiles.some(isProtocolFixtureInput);
  const affected = fullRust || rustSourceChanges.length > 0 || examplesChanged || fixtureChanged;
  if (!affected) return { commands: [], affected: false };

  const commands = [];
  const allChangedSummary = summarizeFiles(changedFiles);

  // 前置资源生成必须先于任何 cargo 编译命令。
  const prepCommands = prepCommandsForRust({ changedFiles, fullRust, exists, root });
  commands.push(...prepCommands);

  const isWindows = group === 'windows';
  const mainManifest = 'src-tauri/Cargo.toml';
  const fixtureManifest = 'src-tauri/protocol-fixture/Cargo.toml';

  if (!isWindows) {
    const fmtReason = fullRust
      ? `Rust 全局输入变更：${summarizeFiles(changedFiles.filter(isGlobalRustInput))}`
      : rustSourceChanges.length > 0
        ? `Rust 源码变更：${summarizeFiles(rustSourceChanges)}`
        : `Rust 输入变更：${allChangedSummary}`;
    commands.push({
      ...cargoCommand('rust-fmt', ['fmt', '--manifest-path', mainManifest, '--all', '--', '--check']),
      reason: fmtReason,
    });
    if (fixtureChanged) {
      commands.push({
        ...cargoCommand('rust-fmt-protocol-fixture', [
          'fmt',
          '--manifest-path',
          fixtureManifest,
          '--all',
          '--',
          '--check',
        ]),
        reason: `协议夹具变更：${summarizeFiles(changedFiles.filter(isProtocolFixtureInput))}`,
      });
    }
  }

  // 带 Clippy 时不再单独跑一遍 cargo check：`clippy --all-targets` 查的是同一份
  // 代码，而且是超集（lib / bin / test / example 都查），少一次整 crate 的元数据
  // 编译。Clippy 排在单测之前，类型错误与 lint 先报。
  const clippyRuns = lint && !isWindows;
  if (clippyRuns) {
    commands.push({
      ...cargoCommand('rust-clippy', [
        'clippy',
        '--manifest-path',
        mainManifest,
        '--locked',
        '--all-targets',
        '--',
        '-D',
        'warnings',
      ]),
      reason: fullRust
        ? `Rust 全量门禁 --lint：${summarizeFiles(changedFiles.filter(isGlobalRustInput))}`
        : `Rust 变更 --lint：${allChangedSummary}`,
    });
  }

  if (!isWindows && !clippyRuns) {
    commands.push({
      ...cargoCommand('rust-check', ['check', '--manifest-path', mainManifest, '--locked']),
      reason: fullRust
        ? `Rust 全局输入变更：${summarizeFiles(changedFiles.filter(isGlobalRustInput))}`
        : `Rust 变更：${summarizeFiles(changedFiles.filter((file) => file.startsWith('src-tauri/src/')))}`,
    });
  }

  if (fullRust || rustSourceChanges.length > 0) {
    // shortcut: 本地只跑变更模块的测试，跨模块回归由 CI 的完整 --lib 兜底；
    // 要在本地跑全量，加 --full-rust-tests。
    const scopes = fullRust || fullRustTests ? null : rustScopePrefixes(rustSourceChanges, root);
    if (scopes) {
      commands.push({
        ...cargoCommand('rust-test-scoped', [
          'test',
          '--manifest-path',
          mainManifest,
          '--locked',
          '--lib',
          '--',
          ...scopes,
        ]),
        reason: `Rust 源码变更，只跑相关模块的测试：${scopes.join(' / ')}（跨模块回归由 CI 的完整 --lib 兜底）`,
      });
    } else {
      commands.push({
        ...cargoCommand('rust-test-full', ['test', '--manifest-path', mainManifest, '--locked', '--lib']),
        reason: fullRust
          ? `Rust 全局输入变更，回退完整 Rust 单测：${summarizeFiles(changedFiles.filter(isGlobalRustInput))}`
          : `Rust 源码变更，回退完整 Rust 单测：${summarizeFiles(rustSourceChanges)}`,
      });
    }
  }

  if (examplesChanged) {
    commands.push({
      ...cargoCommand('rust-check-examples', [
        'check',
        '--manifest-path',
        mainManifest,
        '--locked',
        '--examples',
      ]),
      reason: `src-tauri/examples 变更需要编译覆盖：${summarizeFiles(changedFiles.filter((file) => file.startsWith('src-tauri/examples/')))}`,
    });
  }

  if (fixtureChanged) {
    commands.push({
      ...cargoCommand('build-protocol-fixture', [
        'build',
        '--manifest-path',
        fixtureManifest,
        '--locked',
        '--target-dir',
        'src-tauri/target',
        '--example',
        'p1_protocol_fixture',
      ]),
      reason: `协议夹具变更需要构建产物：${summarizeFiles(changedFiles.filter(isProtocolFixtureInput))}`,
    });
  }

  return { commands, affected: true };
}

function buildJsPlan({ changedFiles, root, exists }) {
  if (!changedFiles.length) return { commands: [], affected: false, testPlan: null };

  const builtinIds = builtinPluginIds(root);
  const rootConfigChanged = changedFiles.some((file) => ROOT_CONFIG_FILES.has(file));
  const changedSet = new Set(changedFiles);
  const reasonFor = (filterFn) => summarizeFiles(changedFiles.filter(filterFn));

  const commands = [];

  // 1. 需要联网 / 生成产物的前置与校验只在相关变更时加入。
  const builtinSource = changedFiles.filter((file) => isBuiltinPluginSource(file, root, builtinIds));
  if (builtinSource.length > 0) {
    commands.push({
      ...nodeCommand('prep-builtin', PREP_BUILTIN),
      reason: `内置插件源码变更需要先重新生成资源：${summarizeFiles(builtinSource)}`,
    });
    commands.push({
      ...nodeCommand('check-builtin', PREP_BUILTIN, ['--check']),
      reason: `内置插件源码变更需要校验资源清单：${summarizeFiles(builtinSource)}`,
    });
  }

  const pstackChanges = changedFiles.filter((file) => isPstackRelated(file));
  if (pstackChanges.length > 0) {
    commands.push({
      ...nodeCommand('prep-pstack', PREP_PSTACK),
      reason: `pstack 相关变更需要生成内置快照：${summarizeFiles(pstackChanges)}`,
    });
    commands.push({
      ...nodeCommand('check-pstack', PREP_PSTACK, ['--check']),
      reason: `pstack 相关变更需要校验内置快照：${summarizeFiles(pstackChanges)}`,
    });
  }

  // 2. 静态检查：任何变更至少跑 invariants；其余按扫描范围与变更类型加。
  commands.push({
    ...nodeCommand('check-invariants', 'scripts/check-invariants.mjs'),
    reason: `任何变更都运行不变量校验：${summarizeFiles(changedFiles)}`,
  });

  const codeChanges = changedFiles.filter(isCodeRelated);
  if (codeChanges.length > 0) {
    commands.push({
      ...nodeCommand('check-duplicates', 'scripts/check-code-duplicates.mjs'),
      reason: `代码目录变更检测重复实现：${summarizeFiles(codeChanges)}`,
    });
  }

  const rustCompileChanges = changedFiles.filter(isRustCompileRelated);
  if (rustCompileChanges.length > 0) {
    commands.push({
      ...nodeCommand('check-cfg-gates', 'scripts/check-cfg-gates.mjs'),
      reason: `Rust cfg 门控相关变更：${summarizeFiles(rustCompileChanges)}`,
    });
  }

  const cargoWorkflowChanges = changedFiles.filter(isCargoOrWorkflowRelated);
  if (cargoWorkflowChanges.length > 0) {
    commands.push({
      ...nodeCommand('check-webdriver-gating', 'scripts/check-webdriver-gating.mjs'),
      reason: `Cargo / workflow / 清单变更检查 WebDriver 门控：${summarizeFiles(cargoWorkflowChanges)}`,
    });
  }

  // 3. 测试索引与命中测试。
  const testFiles = listTestFiles(root);
  const cache = new Map();
  const selectedByCategory = {
    scripts: [],
    smoke: [],
    plugins: [],
    probe: [],
    website: [],
    ui: [],
  };
  const matchedByTest = new Map();
  let fixtureConsumers = [];

  const allTestPaths = [
    ...testFiles.scripts.map((file) => ({ category: 'scripts', file })),
    ...testFiles.smoke.map((file) => ({ category: 'smoke', file })),
    ...testFiles.plugins.map((file) => ({ category: 'plugins', file })),
    ...testFiles.probe.map((file) => ({ category: 'probe', file })),
    ...testFiles.website.map((file) => ({ category: 'website', file })),
    ...testFiles.ui.map((file) => ({ category: 'ui', file })),
  ];

  for (const { category, file } of allTestPaths) {
    const { deps, needsFixture } = buildTestDependencies(root, file, cache);
    let hit = false;
    let reason = null;
    if (rootConfigChanged && (category === 'scripts' || category === 'ui' || category === 'smoke')) {
      hit = true;
      reason = `根配置变更回退全部 ${category} 测试：${summarizeFiles(changedFiles.filter((item) => ROOT_CONFIG_FILES.has(item)))}`;
    } else if (changedSet.has(file)) {
      hit = true;
      reason = `测试文件自身变更：${file}`;
    } else {
      const matched = changedFiles.filter((changed) => deps.matches(changed));
      if (matched.length > 0) {
        hit = true;
        reason = `测试依赖命中：${summarizeFiles(matched)}`;
      }
    }
    if (!hit) continue;
    selectedByCategory[category].push(file);
    matchedByTest.set(file, reason);
    if (needsFixture) fixtureConsumers.push(file);
  }

  // 4. 协议夹具前置（若被选中的脚本测试需要），排在脚本测试之前。
  const scriptTestsSelected = selectedByCategory.scripts;
  if (scriptTestsSelected.length > 0 && fixtureConsumers.length > 0) {
    commands.push({
      ...cargoCommand('build-protocol-fixture', [
        'build',
        '--manifest-path',
        'src-tauri/protocol-fixture/Cargo.toml',
        '--locked',
        '--target-dir',
        'src-tauri/target',
        '--example',
        'p1_protocol_fixture',
      ]),
      reason: `协议夹具测试消费者需要先构建 example：${summarizeFiles(fixtureConsumers)}`,
    });
  }

  const pushTestCommand = (id, files, extraArgs, categoryLabel, reasonForSelected) => {
    if (files.length === 0) return;
    const reasons = files.map((file) => matchedByTest.get(file)).filter(Boolean);
    const uniqueReasons = [...new Set(reasons)].slice(0, 3);
    commands.push({
      id,
      command: process.execPath,
      args: ['--test', ...extraArgs, ...files],
      reason: `${categoryLabel}命中 ${files.length} 个测试文件（${uniqueReasons.join('；')}）`,
    });
  };

  pushTestCommand(
    'js-script-tests',
    selectedByCategory.scripts,
    [],
    'scripts 测试',
  );
  pushTestCommand(
    'js-plugin-tests',
    selectedByCategory.plugins,
    [],
    'plugins 测试',
  );
  pushTestCommand(
    'js-probe-tests',
    selectedByCategory.probe,
    [],
    'probe 测试',
  );
  pushTestCommand(
    'js-website-tests',
    selectedByCategory.website,
    [],
    'website 测试',
  );
  pushTestCommand(
    'js-ui-tests',
    selectedByCategory.ui,
    ['--test-concurrency=6'],
    'UI 测试',
  );

  // smoke-pullstring 是独立脚本入口，不是 node --test 文件。
  for (const file of selectedByCategory.smoke) {
    commands.push({
      id: 'js-smoke-test',
      command: process.execPath,
      args: [file],
      reason: `独立测试脚本命中：${matchedByTest.get(file)}`,
    });
  }

  // 5. UI 构建与预算（仅构建输入变化时；构建必须排在预算检查前）。
  const uiBuildChanges = changedFiles.filter(isUiRebuildInput);
  if (uiBuildChanges.length > 0) {
    const reason = `UI 构建输入变更：${summarizeFiles(uiBuildChanges)}`;
    commands.push({
      id: 'build-ui',
      command: process.execPath,
      args: ['node_modules/vite/bin/vite.js', 'build'],
      reason,
    });
    commands.push({
      ...nodeCommand('check-ui-bundle', 'scripts/check-ui-bundle-budget.mjs'),
      reason: `${reason}（构建后校验产物体积预算）`,
    });
  }

  const affected = commands.length > 0;
  return {
    commands,
    affected,
    testPlan: { selectedByCategory, matchedByTest },
  };
}

function dedupeCommands(commands) {
  const seen = new Set();
  const out = [];
  for (const command of commands) {
    const key = `${command.command}\u0000${command.args.join('\u0000')}`;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(command);
  }
  return out;
}

/**
 * 纯计划函数：给定变更文件、分组与前置产物存在性，返回结构化计划。
 */
export function planImpact({
  changedFiles = [],
  group = 'all',
  lint = false,
  fullRustTests = false,
  incremental = false,
  base = null,
  root = ROOT,
  exists = existsSync,
} = {}) {
  const normalized = normalizeFileList(changedFiles);
  const jsPlan = buildJsPlan({ changedFiles: normalized, root, exists });
  const rustPlan = buildRustPlan({
    changedFiles: normalized,
    group: 'rust',
    lint,
    root,
    exists,
    fullRustTests,
  });
  const windowsPlan = buildRustPlan({
    changedFiles: normalized,
    group: 'windows',
    lint: false,
    root,
    exists,
    fullRustTests,
  });

  const groups = {
    js: jsPlan.affected,
    rust: rustPlan.affected,
    windows: windowsPlan.affected,
  };

  let commands;
  if (group === 'js') commands = jsPlan.commands;
  else if (group === 'rust') commands = rustPlan.commands;
  else if (group === 'windows') commands = windowsPlan.commands;
  else commands = dedupeCommands([...jsPlan.commands, ...rustPlan.commands]);

  return {
    base,
    changedFiles: normalized,
    commands,
    groups,
    incremental,
  };
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

export function parseArgs(argv) {
  const options = {
    plan: false,
    json: false,
    files: null,
    base: undefined,
    group: 'all',
    lint: false,
    fullRustTests: false,
    incremental: false,
    githubOutput: false,
  };
  const files = [];
  let sawFiles = false;

  for (let index = 0; index < argv.length; index += 1) {
    let arg = argv[index];
    if (arg === '--plan') {
      options.plan = true;
      continue;
    }
    if (arg === '--json') {
      options.json = true;
      continue;
    }
    if (arg === '--lint') {
      options.lint = true;
      continue;
    }
    if (arg === '--full-rust-tests') {
      options.fullRustTests = true;
      continue;
    }
    if (arg === '--incremental') {
      options.incremental = true;
      continue;
    }
    if (arg === '--github-output') {
      options.githubOutput = true;
      continue;
    }
    if (arg === '--files' || arg === '--base' || arg === '--group') {
      if (index + 1 >= argv.length) throw new Error(`${arg} 缺少参数值`);
      const value = argv[index + 1];
      index += 1;
      if (arg === '--files') {
        sawFiles = true;
        for (const item of String(value).split(',')) files.push(item);
      } else if (arg === '--base') {
        options.base = value;
      } else {
        options.group = value;
      }
      continue;
    }
    if (arg.startsWith('--files=')) {
      sawFiles = true;
      for (const item of arg.slice('--files='.length).split(',')) files.push(item);
      continue;
    }
    if (arg.startsWith('--base=')) {
      options.base = arg.slice('--base='.length);
      continue;
    }
    if (arg.startsWith('--group=')) {
      options.group = arg.slice('--group='.length);
      continue;
    }
    throw new Error(`未知参数：${arg}`);
  }

  if (!['js', 'rust', 'windows', 'all'].includes(options.group)) {
    throw new Error(`--group 只能是 js、rust、windows 或 all，收到：${options.group}`);
  }
  if (sawFiles) options.files = files;
  return options;
}

function formatCommand(command) {
  return [command.command, ...command.args].join(' ');
}

export function formatPlan(plan) {
  const lines = [];
  lines.push(`比较基准：${plan.base ?? '(显式文件列表)'}`);
  if (plan.changedFiles.length === 0) {
    lines.push('变更文件：0（没有需要执行的检查）');
  } else {
    lines.push(`变更文件：${plan.changedFiles.length}`);
    for (const file of plan.changedFiles.slice(0, 40)) lines.push(`  - ${file}`);
    if (plan.changedFiles.length > 40) {
      lines.push(`  ... 其余 ${plan.changedFiles.length - 40} 个文件`);
    }
  }
  lines.push(
    `受影响组：js=${plan.groups.js ? 'true' : 'false'} rust=${plan.groups.rust ? 'true' : 'false'} windows=${plan.groups.windows ? 'true' : 'false'}`,
  );
  if (plan.incremental) {
    lines.push('cargo 增量编译：开（CARGO_PROFILE_DEV_INCREMENTAL=true）');
  }
  if (plan.commands.length === 0) {
    lines.push('计划：无（未命中需要执行的检查）');
  } else {
    lines.push('计划：');
    plan.commands.forEach((command, index) => {
      lines.push(`  ${index + 1}. [${command.id}] ${formatCommand(command)}`);
      lines.push(`     原因：${command.reason}`);
    });
  }
  return lines.join('\n');
}

export function runCommand({ command, args }) {
  const dir = mkdtempSync(join(tmpdir(), 'xlink-check-'));
  try {
    return spawnSync(command, args, {
      cwd: ROOT,
      stdio: 'inherit',
      env: { ...process.env, TEMP: dir, TMP: dir, TMPDIR: dir },
    });
  } finally {
    rmSync(dir, { recursive: true, force: true, maxRetries: 3 });
  }
}

function main() {
  let options;
  try {
    options = parseArgs(process.argv.slice(2));
  } catch (error) {
    console.error(`test-impact: ${error.message}`);
    process.exit(2);
  }

  const resolved = resolveChangedFiles({
    root: ROOT,
    baseRef: options.base,
    files: options.files,
  });
  if (resolved.warning) console.error(`test-impact: 警告：${resolved.warning}`);

  const plan = planImpact({
    changedFiles: resolved.changedFiles,
    group: options.group,
    lint: options.lint,
    fullRustTests: options.fullRustTests,
    incremental: options.incremental,
    base: resolved.base,
    root: ROOT,
  });

  if (options.incremental) {
    // 开增量编译：改 Rust 代码后的重编译 130s → 约 36s，代价是
    // target/debug/incremental 缓存（约 6.5GB，可按需清理）。首次构建比不开
    // 更慢（约 189s vs 130s），连续迭代才划算。
    process.env.CARGO_PROFILE_DEV_INCREMENTAL = 'true';
  }

  if (options.json) {
    process.stdout.write(`${JSON.stringify(plan, null, 2)}\n`);
  } else {
    process.stdout.write(`${formatPlan(plan)}\n`);
  }

  if (options.githubOutput) {
    const outputPath = process.env.GITHUB_OUTPUT;
    if (outputPath) {
      appendFileSync(
        outputPath,
        `js=${plan.groups.js ? 'true' : 'false'}\nrust=${plan.groups.rust ? 'true' : 'false'}\n`,
      );
    }
    return;
  }

  if (options.plan || options.json) return;

  if (resolved.changedFiles.length === 0) {
    return;
  }

  for (const command of plan.commands) {
    process.stdout.write(`\n▶ [${command.id}] ${formatCommand(command)}\n  原因：${command.reason}\n`);
    const result = runCommand(command);
    if (result.error) {
      console.error(`test-impact: 无法执行 ${formatCommand(command)}：${result.error.message}`);
      process.exitCode = 1;
      return;
    }
    if (result.status !== 0) {
      process.exitCode = result.status ?? 1;
      return;
    }
  }
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  main();
}
