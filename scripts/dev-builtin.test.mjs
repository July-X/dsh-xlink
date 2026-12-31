// dev 启动的前置接线：`tauri dev` 的 build script 会检查 tauri.conf.json 里
// 登记的 bundle.resources，其中 resources/builtin-plugins 是 prep:builtin 的
// 生成产物（不进 git）。2026-10-09 实测：dev 这条链漏挂前置，新 clone 上
// `pnpm run dev` 直接死在「resource path `resources\builtin-plugins` doesn't
// exist」。这里钉的不是行为（行为测试要真起 tauri），是接线形状——
// prep 的接线必须存在，且必须在 spawn tauri 之前。
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import test from 'node:test';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');

test('dev.mjs 在 spawn tauri 之前先执行内嵌插件资源生成', () => {
  const source = read('./dev.mjs');
  // 钉的是「真的执行了生成」这一步（spawnSync 调用本体），不是「提过这个
  // 路径」——只搜路径字符串的话，把调用摘掉、留一句注释都能骗过测试
  //（2026-10-09 反向验实测抓到过这个洞）。
  const invocation = source.match(/spawnSync\(\s*process\.execPath,\s*\[prepareBuiltin\]/);
  assert.ok(
    invocation,
    'dev.mjs 里找不到 spawnSync 执行 prepare-builtin 的调用——dev 会在新 clone 上死于 tauri 资源检查',
  );
  const spawnAt = source.indexOf('spawn(process.execPath, [tauriCli');
  assert.ok(spawnAt !== -1, 'dev.mjs 里找不到 spawn tauri 的调用（结构变了？请同步本测试）');
  assert.ok(
    invocation.index < spawnAt,
    'prep 的执行必须出现在 spawn tauri 之前——顺序反了，资源检查死在生成之前，等于没挂',
  );
});

test('package.json 的每条 tauri build 入口都先跑 prep:builtin', () => {
  const pkg = JSON.parse(read('../package.json'));
  for (const script of ['build', 'build:win', 'build:mac-intel', 'build:mac-arm64']) {
    assert.match(
      pkg.scripts[script] ?? '',
      /prep:builtin/,
      `${script} 没有先跑 prep:builtin——与 dev 同一类回归：tauri 的资源检查会在新 clone 上拦死它`,
    );
  }
});

// --- 资源管线 ↔ Rust 登记表：两份各管一门语言，必须一致 ------------------------
//
// 2026-10-12 加第二个内置插件（ponytail）时才暴露出来的一处**结构性**裂缝：
// `BuiltinSpec::entries`（Rust，物化时复制哪些）与 prep 脚本的 `BUILTINS[].entries`
// （JS，打包时复制哪些）是同一份清单的两份实现。它们不一致时的症状极难定位：
// 多出来的那份「打包了但没物化」看着一切正常，少掉的那份「物化时找不到目录」
// 报的是「应用资源可能不完整，请重新安装 dsh-xlink」——把源码侧的错报成用户
// 的安装包坏了。
//
// 两边**不可能**合成一份（一个 Rust、一个 Node，跨不过去），所以这里钉死它们
// 必须一致。解析刻意用最笨的正则：登记表是编译期常量，形状变了本条就该红，
// 而不是悄悄放过一种新写法。

/** 从 Rust 的 `BUILTINS` 常量里读出 `{ id, entries }`。 */
function rustRegistry() {
  const source = read('../src-tauri/src/plugins/builtin/builtins.rs');
  const block = source.match(/pub\(crate\) const BUILTINS:[^=]*=\s*&\[([\s\S]*?)\n\];/);
  assert.ok(block, 'builtins.rs 里找不到 BUILTINS 常量（结构变了？请同步本测试）');
  // id 在登记表里写成常量名（`id: OPENAI_OAUTH`）。**按声明解析，不在这里
  // 逐个映射**：2026-10-14 加第三个内置插件时，硬编码的映射表把新插件的 id
  // 读成了常量名（`MEMORY`），报的是「两侧 id 集合不一致」——而真正的原因只是
  // 判据少一个分支。声明解析器不认识的名字会原样出现在比较里，照样红得清楚。
  const constants = new Map();
  for (const match of source.matchAll(/const\s+([A-Z_]+)\s*:\s*&str\s*=\s*"([^"]+)";/g)) {
    constants.set(match[1], match[2]);
  }
  const out = [];
  // 每个条目从 `id:` 到下一个 `},` 之间的那几行。
  for (const chunk of block[1].split(/\n\s{4}\},/)) {
    const id = /\n\s{8}id:\s*([A-Z_]+),/.exec(chunk);
    const entries = /\n\s{8}entries:\s*&\[([\s\S]*?)\],/.exec(chunk);
    if (!id || !entries) continue;
    out.push({
      id: constants.get(id[1]) ?? id[1],
      entries: [...entries[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]),
    });
  }
  // 内部模块（SHELL_NAVIGATION / HOOK_ANALYSIS 这类无用户开关的常量）逐个
  // 解析：按「const NAME: BuiltinSpec」全量扫，id 从块内的字符串字面量读，
  // 不在这里列名单——加第三个内部模块时本条不红，两侧 id 集合对比自然拦住漏登。
  for (const internal of source.matchAll(
    /const\s+([A-Z_]+):\s*BuiltinSpec\s*=\s*BuiltinSpec\s*\{([\s\S]*?)\n\};/g,
  )) {
    const id = /\n\s{4}id:\s*"([^"]+)",/.exec(internal[2]);
    const entries = /entries:\s*&\[([^\]]+)\]/.exec(internal[2]);
    assert.ok(id && entries, `内部模块 ${internal[1]} 的登记形状变了？请同步本测试`);
    out.push({ id: id[1], entries: [...entries[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]) });
  }
  return out;
}

/** 从 prep 脚本的 `BUILTINS` 里读出 `{ id, entries }`。 */
function jsRegistry() {
  const source = read('./prepare-builtin-plugins.mjs');
  const block = source.match(/const BUILTINS = \[([\s\S]*?)\n\];/);
  assert.ok(block, 'prepare-builtin-plugins.mjs 里找不到 BUILTINS 登记表');
  return [...block[1].matchAll(/id:\s*'([^']+)',[\s\S]*?entries:\s*\[([\s\S]*?)\]/g)].map((m) => ({
    id: m[1],
    entries: [...m[2].matchAll(/'([^']+)'/g)].map((x) => x[1]),
  }));
}

test('两份内置插件登记表（Rust 物化 / JS 打包）逐项一致', () => {
  const rust = rustRegistry();
  const js = jsRegistry();
  assert.ok(rust.length > 0, 'Rust 登记表解析出 0 项——判据自己坏了，必须红');
  assert.ok(js.length > 0, 'JS 登记表解析出 0 项——判据自己坏了，必须红');
  assert.deepEqual(
    rust.map((entry) => entry.id).sort(),
    js.map((entry) => entry.id).sort(),
    '两侧登记的内置插件 id 集合不一致：多出来的那份「打包了但没物化」，少掉的「物化时报安装包不完整」',
  );
  for (const entry of rust) {
    const other = js.find((x) => x.id === entry.id);
    assert.deepEqual(
      [...entry.entries].sort(),
      [...other.entries].sort(),
      `${entry.id}: Rust 的物化清单与 prep 的打包清单必须逐项一致`,
    );
  }
});

test('每个内置插件都有源码目录，且 package.json 的 name 与 id 对得上', () => {
  for (const entry of jsRegistry()) {
    const pkg = JSON.parse(read(`../plugins/${entry.id}/package.json`));
    assert.equal(
      pkg.name,
      `xlink-${entry.id}`,
      `${entry.id}: 包名必须是 xlink-<id>——接线行 id / settingsNs 靠它对上`,
    );
    if (entry.entries.includes('client')) {
      assert.equal(pkg.exports?.['./client'], './client/client.js',
        `${entry.id}: 物化了 client/ 就必须有 exports["./client"]，否则内核加载客户端半边会白屏`);
      assert.equal(pkg.dsh?.client?.platform, 'web',
        `${entry.id}: 客户端模块必须声明 dsh.client.platform = "web"`);
    }
    for (const item of entry.entries) {
      assert.ok(
        existsSync(new URL(`../plugins/${entry.id}/${item}`, import.meta.url)),
        `${entry.id}: 登记表列了 ${item}，但 plugins/${entry.id}/${item} 不存在——prep 会因此中止`,
      );
    }
  }
});

test('内置插件恰好七个可选 + 五个内部模块（再新增时这条要一起改）', () => {
  // 与 Rust 侧 `builtins.rs` 的
  // `assert_eq!(BUILTINS.len(), 7, "改了登记表就在这里说一句为什么")` **对称**：
  // 两侧各钉一次。只改一侧会留下一份「打包了但没物化」或「物化了但没打包」的
  // 插件，而症状要到真机装一次才看得见——所以计数这件事两边都要有人拦。
  //
  // 第四条是 `official-chat`（2026-10-20 加）：它与前三个不是一类——没有上游
  // 内容（官网正文属于用户自己的账号数据），但多了一枚**内核客户端模块**
  // （工作台 `@` 菜单里的「Web Chat」那一组来源；组名原为「官方对话」，izzy
  // 2026-10-21 点名改的，`7eef039`）。
  //
  // 第五条是 `side-chat`（2026-12-01 加）：侧边提问与会话转正（默认关闭、仅 DSH），
  // 含零 peer host 与右栏客户端模块。
  // 第六条是 `openai-keys`（2026-12-09 加）：本地 OpenAI API Key 管理（默认关闭、
  // 仅 DSH 工作台），host 零 peer，client 是设置页。
  // 第七条是 `prompt-suggestion`（2026-12-31 加）：输入框对话建议（默认关闭、仅 DSH），
  // host 零 peer，client 提供幽灵建议、Tab 接受与插件页模型选择卡片。
  //
  // 第二个内部模块是 `hook-analysis`（2026-11-18 加）：壳内部 Hook 分析交接，
  // 无用户开关，与 shell-navigation 同一类——host 是客户端模块的加载锚点。
  // 第三个内部模块是 `side-chat-preset`，负责已有侧聊会话的恢复。
  // 第四个为兼容内核提供 Antigravity 预设；用户在会话里发起连接。
  const rust = rustRegistry();
  const js = jsRegistry();
  assert.equal(
    rust.length,
    12,
    '应交付七个可选内置插件和五个内部模块',
  );
  assert.equal(
    js.length,
    12,
    'prep 必须包含七个可选内置插件和五个内部模块',
  );
  assert.ok(
    js.some((entry) => entry.id === 'account-switch') && rust.some((entry) => entry.id === 'account-switch'),
    'account-switch 必须同时登记进 prep 与 Rust 登记表',
  );
  assert.ok(
    js.some((entry) => entry.id === 'side-chat') && rust.some((entry) => entry.id === 'side-chat'),
    'side-chat 必须同时登记进 prep 与 Rust 登记表',
  );
  assert.ok(
    js.some((entry) => entry.id === 'official-chat'),
    'official-chat 必须登记进内置插件表——它是工作台 @ 菜单里「Web Chat」那一组的来源（组名原为「官方对话」，izzy 2026-10-21 点名改的，`7eef039`）',
  );
  assert.ok(
    js.some((entry) => entry.id === 'openai-keys') && rust.some((entry) => entry.id === 'openai-keys'),
    'openai-keys 必须同时登记进 prep 与 Rust 登记表',
  );
  assert.ok(
    js.some((entry) => entry.id === 'prompt-suggestion') && rust.some((entry) => entry.id === 'prompt-suggestion'),
    'prompt-suggestion 必须同时登记进 prep 与 Rust 登记表',
  );
  assert.ok(
    rust.some((entry) => entry.id === 'official-chat'),
    'official-chat 必须登记进 Rust 登记表（物化侧）',
  );
});

// --- workflow -----------------------------------------------------------------
//
// 上面两条只钉了本地入口。2026-10-09 发 v0.4.4 时 CI 与发布流水线同时红：
// 两个 workflow 在 `pnpm install` 之后直接开编，从没跑过 prep:builtin，
// 于是 quality job 的 cargo test 与两个平台的 tauri build 全都死在
// `resource path 'resources/builtin-plugins' doesn't exist`。上面那两条判据
// 全绿——它们看的是 dev.mjs 与 package.json，看不见 workflow。
//
// 判据取「会跑 build script 的 cargo 子命令」而不是「文件里提没提 prep」：
// cargo fmt 不编译，cargo build/check/test/clippy 都编译。case-insensitive 是
// 为了连 `Cargo` 与 `CARGO` 一起算——Windows runner 上拼错大小写同样会编译。

const WORKFLOWS = [
  '../.github/workflows/desktop-ci.yml',
  '../.github/workflows/desktop-release.yml',
  '../.github/workflows/desktop-release-cache.yml',
];

/** 把 workflow 切成 job 块（只取 `jobs:` 之后、两空格缩进的 job id）。 */
function jobBlocks(source) {
  const lines = source.split('\n');
  const jobsStart = lines.findIndex((line) => /^jobs:\s*$/.test(line));
  assert.notEqual(jobsStart, -1, 'workflow 里找不到 jobs: 段（结构变了？请同步本测试）');
  const blocks = [];
  let current = null;
  for (const line of lines.slice(jobsStart + 1)) {
    const header = line.match(/^ {2}([A-Za-z0-9_-]+):\s*$/);
    if (header) {
      current = { name: header[1], lines: [] };
      blocks.push(current);
      continue;
    }
    if (current) current.lines.push(line);
  }
  return blocks;
}

test('每个会编译 Rust 的 workflow job 都先生成内嵌插件资源', () => {
  for (const workflow of WORKFLOWS) {
    const source = read(workflow);
    const jobs = jobBlocks(source);
    assert.ok(jobs.length > 0, `${workflow}: 没解析出任何 job——判据自己失效时必须红`);

    const compilation = /\bcargo\s+(build|check|test|clippy|run)\b|\btauri\s+(build|dev)\b|\b(?:pnpm|npm) run check:rust:(?:ci|tests)\b|\bnode scripts\/test-impact\.mjs\b[^\n]*--group\s+(?:rust|windows|all)\b/i;
    const compiling = jobs.map((job) => ({
      name: job.name,
      source: job.lines.filter((line) => !line.trimStart().startsWith('#')).join('\n'),
    })).filter((job) => compilation.test(job.source));
    // 同样是为了「判据在空转」时能响：解析不出编译型 job 就说明匹配式坏了，
    // 而不是「所有 job 都不编译所以通过」。
    assert.ok(
      compiling.length > 0,
      `${workflow}: 没解析出任何编译型 job——cargo 子命令匹配式可能已经与 workflow 脱节`,
    );

    for (const job of compiling) {
      const prepareAt = job.source.search(/^\s+run:\s+(?:pnpm run prep:builtin|node scripts\/prepare-builtin-plugins\.mjs)\s*$/m);
      // 走 check:rust:tests 或 test-impact.mjs 的 job 不必再单列一步：那些命令
      // 自己先备产物（package.json 的前置由 check-entrypoints.test.mjs 钉住，
      // test-impact 的 prep 顺序由 test-impact.test.mjs 钉住）。
      const viaRustScript = job.source.search(
        /^\s+run:\s+(?:(?:pnpm|npm) run check:rust:(?:ci|tests)|node scripts\/test-impact\.mjs\b[^\n]*--group\s+(?:rust|windows|all)\b)/m,
      );
      assert.ok(
        (prepareAt >= 0 && prepareAt < job.source.search(compilation)) || viaRustScript >= 0,
        `${workflow} 的 job「${job.name}」会编译但没生成内嵌插件资源——` +
          'tauri 的 build script 会校验 bundle.resources，新 checkout 上必然死于 ' +
          "`resource path 'resources/builtin-plugins' doesn't exist`",
      );
    }
  }
});
