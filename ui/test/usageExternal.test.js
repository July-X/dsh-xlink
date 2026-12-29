// 「模型用量」窗口的**外部来源**能力：三个单选页签（ChatGPT / MiniMax / Orca）
// 选中的外部 Agent 工具的对话 token 用量也算进来。
//
// 这条链路上有三件事单测能钉住、别处钉不住：
//  ① **只扫选中的页签**——后端按参数决定读什么，前端不能偷偷多传来源；
//  ② **页签状态的真值在 Rust 侧**——前端那份只是镜像，每次拉取都以
//     `external_sources` 为准；
//  ③ **概览卡片不扫外部来源**——它不显示那些数据，不该为它付扫描成本。
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { allRulesIncludingVue, effectiveDeclaration } from './lib/css-cascade.mjs';
import { usageView } from './lib/ipc-fixtures.mjs';

const calls = [];
let nextData = null;

const core = {
  invoke(cmd, args) {
    calls.push({ cmd, args });
    if (cmd === 'get_model_usage') return Promise.resolve(nextData);
    if (cmd === 'set_usage_external_sources') {
      return Promise.resolve(args.sources);
    }
    return Promise.resolve(null);
  },
  Channel: class {
    onmessage = null;
  },
};

globalThis.window = { __TAURI__: { core }, navigator: { userAgent: 'node' } };
globalThis.document = {
  hidden: false,
  createElement: () => ({}),
  body: { classList: { toggle() {} } },
};
Object.defineProperty(globalThis, 'navigator', {
  configurable: true,
  value: { userAgent: 'node' },
});

const usageModule = await import('../src/usage/usage.js');
const {
  usage,
  usageSummary,
  refreshUsage,
  loadUsageSummary,
  setExternalSources,
  EXTERNAL_SOURCE_TABS,
  selectedExternalSource,
  externalSourceSelection,
  externalSourceKeyTarget,
  tabKeyTarget,
  useExternalSourceTabs,
  normalizeCoverage,
  coverageStatusLabel,
  coverageDescription,
  coverageSummary,
  usageCoverageItems,
  externalCoverageRoster,
  installedExternalTabs,
  nextAutoReselectSource,
  formatExternalNote,
} = usageModule;

const panelSource = readFileSync(
  new URL('../src/usage/UsageAnalysisPanel.vue', import.meta.url),
  'utf8'
);
const windowSource = readFileSync(new URL('../src/usage/UsageWindow.vue', import.meta.url), 'utf8');
const statsSource = readFileSync(
  new URL('../src/usage/UsageSourceStats.vue', import.meta.url),
  'utf8'
);
const coverageSource = readFileSync(
  new URL('../src/usage/ExternalCoverage.vue', import.meta.url),
  'utf8'
);
// 模板与样式都带大段解释「为什么这么写」的中文注释，注释里常原样引用被判据
// 的词——按整份文件找会把自己写的解释当成命中。只取模板段。
const panelTemplate = panelSource.slice(
  panelSource.indexOf('<template>'),
  panelSource.indexOf('<style')
);
const template = windowSource.slice(
  windowSource.indexOf('<template>'),
  windowSource.indexOf('<style')
);
const statsTemplate = statsSource.slice(
  statsSource.indexOf('<template>'),
  statsSource.indexOf('<style')
);
const coverageTemplate = coverageSource.slice(
  coverageSource.indexOf('<template>'),
  coverageSource.indexOf('<style')
);
const coverageScript = coverageSource.slice(
  coverageSource.indexOf('<script setup>'),
  coverageSource.indexOf('</script>')
);

function reset() {
  calls.length = 0;
  nextData = null;
  usage.externalCache = {};
}

test('概览卡片不扫外部来源；窗口首读按后端保存的页签扫', async () => {
  reset();
  nextData = usageView({ external_sources: { codex: true, minimax: false, orca: false }, external: [] });
  await loadUsageSummary();
  assert.equal(calls.length, 1);
  assert.equal(calls[0].cmd, 'get_model_usage');
  assert.deepEqual(
    calls[0].args.external,
    { codex: false, minimax: false, orca: false },
    '概览卡片显式传全 false：它不显示外部来源，也不该为它付扫描成本'
  );

  reset();
  nextData = usageView({ external_sources: { codex: true, minimax: false, orca: false }, external: [] });
  await refreshUsage();
  assert.equal(calls[0].args.external, null, '省略 = 用后端已保存的页签');
});

// 页签顺序就是迁移顺序：ChatGPT → MiniMax → Orca。
test('来源映射固定：ChatGPT→codex、MiniMax→minimax、Orca→orca', () => {
  assert.deepEqual(
    EXTERNAL_SOURCE_TABS.map((tab) => [tab.label, tab.source]),
    [
      ['ChatGPT', 'codex'],
      ['MiniMax', 'minimax'],
      ['Orca', 'orca'],
    ]
  );
  for (const tab of EXTERNAL_SOURCE_TABS) {
    assert.deepEqual(
      externalSourceSelection(tab.source),
      {
        codex: tab.source === 'codex',
        minimax: tab.source === 'minimax',
        orca: tab.source === 'orca',
      },
      `${tab.label} 只能选中自己，不能叠加别的来源`
    );
  }
});

// 页签显隐看本机安装情况：coverage 的四态里只有 not_installed 隐藏页签；
// no_data 也是已安装（显示空态）。没有 coverage 时 fail open，不能把页签藏光。
test('来源页签按安装情况显示：未安装隐藏，无数据保留，无 coverage 时 fail open', () => {
  const withCoverage = (rows, overrides = {}) => ({
    external: [{ source: 'codex', coverage: rows, days: [], ...overrides }],
    external_sources: { codex: true, minimax: false, orca: false },
  });
  const row = (source, label, status) => ({ source, label, status, detail: '' });

  const allNotInstalled = withCoverage([
    row('codex', 'ChatGPT', 'not_installed'),
    row('minimax', 'MiniMax', 'not_installed'),
    row('orca', 'Orca', 'not_installed'),
  ]);
  assert.deepEqual(installedExternalTabs(allNotInstalled), [], '三个都未安装时不显示任何来源页签');

  const onlyMinimax = withCoverage([
    row('codex', 'ChatGPT', 'not_installed'),
    row('minimax', 'MiniMax', 'exact'),
    row('orca', 'Orca', 'not_installed'),
  ]);
  assert.deepEqual(
    installedExternalTabs(onlyMinimax).map((tab) => tab.label),
    ['MiniMax'],
    '只有 MiniMax 已安装时只保留 MiniMax'
  );

  const codexNoData = withCoverage([
    row('codex', 'ChatGPT', 'no_data'),
    row('minimax', 'MiniMax', 'not_installed'),
    row('orca', 'Orca', 'not_installed'),
  ]);
  assert.deepEqual(
    installedExternalTabs(codexNoData).map((tab) => tab.label),
    ['ChatGPT'],
    'no_data 也算已安装，显示空态而不是隐藏'
  );

  // coverage 数组顺序不参与页签排序：始终按 ChatGPT → MiniMax → Orca。
  const shuffled = withCoverage([
    row('orca', 'Orca', 'exact'),
    row('minimax', 'MiniMax', 'quota_only'),
    row('codex', 'ChatGPT', 'no_data'),
  ]);
  assert.deepEqual(
    installedExternalTabs(shuffled).map((tab) => tab.source),
    ['codex', 'minimax', 'orca'],
    '已安装页签保持固定顺序'
  );

  for (const noCoverage of [
    { external: [] },
    { external: [{ source: 'codex' }] },
    { external: [{ source: 'codex', coverage: [] }] },
    null,
  ]) {
    assert.deepEqual(
      installedExternalTabs(noCoverage).map((tab) => tab.label),
      ['ChatGPT', 'MiniMax', 'Orca'],
      '没有 coverage（加载中 / 扫描失败）时 fail open 返回全部三个'
    );
  }

  const failOpen = installedExternalTabs({ external: [] });
  assert.notEqual(
    failOpen,
    EXTERNAL_SOURCE_TABS,
    '无 coverage 时返回页签列表的副本，避免调用方误改共享常量'
  );
  assert.deepEqual(failOpen, EXTERNAL_SOURCE_TABS);

  // 名册取第一份非空 coverage，原样保留四态（包括未安装），供页签与提示共用。
  const rosterData = {
    external: [
      { source: 'codex', coverage: [] },
      {
        source: 'minimax',
        coverage: [
          row('codex', 'ChatGPT', 'not_installed'),
          row('minimax', 'MiniMax', 'exact'),
          row('orca', 'Orca', 'no_data'),
        ],
      },
      { source: 'orca', coverage: [row('orca', 'Orca', 'exact')] },
    ],
  };
  assert.deepEqual(externalCoverageRoster(rosterData), [
    { source: 'codex', label: 'ChatGPT', status: 'not_installed' },
    { source: 'minimax', label: 'MiniMax', status: 'exact' },
    { source: 'orca', label: 'Orca', status: 'no_data' },
  ]);
  assert.deepEqual(externalCoverageRoster({ external: [] }), []);
});

// 自动重选状态机：切换失败回滚时同一来源只自动试一次；成功切到可用页签后
// 守卫必须清空，否则之后同一来源再次不可用会被错误跳过。
test('自动重选状态机：记录尝试、加载中保留、可用后清空、换来源可重试', () => {
  const tabs = [{ source: 'minimax' }, { source: 'orca' }];
  const first = nextAutoReselectSource({
    tabs,
    selected: 'codex',
    loading: false,
    attempted: null,
  });
  assert.deepEqual(
    first,
    { action: 'reselect', source: 'minimax', attempted: 'codex' },
    '有可用页签且选中来源不可用时要重选并记录尝试'
  );
  assert.deepEqual(
    nextAutoReselectSource({
      tabs,
      selected: 'codex',
      loading: false,
      attempted: first.attempted,
    }),
    { action: 'none', attempted: 'codex' },
    '同一个不可用来源已经自动尝试过，失败回滚后不再重复'
  );
  assert.deepEqual(
    nextAutoReselectSource({ tabs, selected: 'minimax', loading: false, attempted: 'codex' }),
    { action: 'none', attempted: null },
    '选中来源已可用时清空 attempted'
  );
  assert.deepEqual(
    nextAutoReselectSource({ tabs, selected: 'minimax', loading: true, attempted: 'codex' }),
    { action: 'none', attempted: 'codex' },
    '切换在途时 activeSource 只是乐观值，不能据此清守卫'
  );
  assert.deepEqual(
    nextAutoReselectSource({ tabs, selected: 'codex', loading: true, attempted: 'codex' }),
    { action: 'none', attempted: 'codex' },
    '切换在途时不重复排队，并保留 attempted'
  );
  assert.deepEqual(
    nextAutoReselectSource({ tabs: [], selected: 'codex', loading: false, attempted: 'codex' }),
    { action: 'none', attempted: 'codex' },
    '没有可用页签时保持现状'
  );
  assert.deepEqual(
    nextAutoReselectSource({ tabs: null, selected: 'codex', loading: false, attempted: null }),
    { action: 'none', attempted: null },
    '页签列表缺失时保持现状'
  );
  assert.deepEqual(
    nextAutoReselectSource({ tabs, selected: 'codex', loading: false, attempted: 'orca' }),
    { action: 'reselect', source: 'minimax', attempted: 'codex' },
    '用户换过选择（attempted 是另一来源）时允许重新自动重选'
  );
});

test('自动重选只在外部正文实例注册，loading 变化会触发守卫复位，手动刷新可复位', () => {
  const script = windowSource.slice(
    windowSource.indexOf('<script setup>'),
    windowSource.indexOf('</script>')
  );
  assert.match(script, /if \(!showExternal\.value\) return;/, 'workbench 实例不注册自动重选');
  assert.match(
    script,
    /watch\(\s*\[availableSourceTabs, activeSource, \(\) => isLoading\('usageExternal'\)\]/,
    'watch 依赖要包含 loading，成功切换结束才能再跑一次清理守卫'
  );
  assert.match(
    script,
    /nextAutoReselectSource\(\{[\s\S]{0,200}attempted: autoReselectFor/,
    'watch 必须走可单测的状态机'
  );
  assert.match(script, /autoReselectFor = next\.attempted;/, 'attempted 要写回守卫');
  assert.match(
    script,
    /if \(next\.action === 'reselect'\) onTabSelect\(next\.source\);/,
    '只有 reselect 才调用切换'
  );
  assert.match(script, /\{ immediate: true \}/, '数据已就绪后才挂载的实例也要校正');
  assert.match(
    script,
    /function onRefresh\(\) \{\s*autoReselectFor = null;/,
    '手动刷新是可再尝试的复位入口'
  );
});

// 页签的 roving tabindex：左右循环、Home / End 到首尾，其它键不处理。
test('页签键盘导航：ArrowLeft/ArrowRight 循环，Home/End 到首尾', () => {
  assert.equal(externalSourceKeyTarget('ArrowRight', 0, 3), 1);
  assert.equal(externalSourceKeyTarget('ArrowRight', 2, 3), 0);
  assert.equal(externalSourceKeyTarget('ArrowLeft', 0, 3), 2);
  assert.equal(externalSourceKeyTarget('ArrowLeft', 1, 3), 0);
  assert.equal(externalSourceKeyTarget('Home', 2, 3), 0);
  assert.equal(externalSourceKeyTarget('End', 0, 3), 2);
  assert.equal(externalSourceKeyTarget('Enter', 1, 3), null);
  assert.equal(externalSourceKeyTarget('ArrowRight', 0, 0), null);
  // 页面级「套餐与工作台 / 三方工具」两个页签共用同一份键位表：
  // 左右在两枚之间循环，Home / End 落到首尾。
  assert.equal(tabKeyTarget('ArrowRight', 0, 2), 1);
  assert.equal(tabKeyTarget('ArrowRight', 1, 2), 0);
  assert.equal(tabKeyTarget('ArrowLeft', 0, 2), 1);
  assert.equal(tabKeyTarget('Home', 1, 2), 0);
  assert.equal(tabKeyTarget('End', 0, 2), 1);
  assert.equal(tabKeyTarget('Enter', 0, 2), null);
  for (const key of ['ArrowRight', 'ArrowLeft', 'Home', 'End']) {
    assert.equal(
      tabKeyTarget(key, 1, 3),
      externalSourceKeyTarget(key, 1, 3),
      `外部来源页签与页面级页签对 ${key} 的映射必须一致`,
    );
  }
});

// 旧版三布尔设置迁移：第一个为 true 的来源胜出，全 false 默认 ChatGPT。
test('旧三布尔设置迁移到第一个为 true 的页签，全 false 默认 ChatGPT', () => {
  assert.equal(selectedExternalSource({ codex: true, minimax: true, orca: true }), 'codex');
  assert.equal(selectedExternalSource({ codex: false, minimax: true, orca: true }), 'minimax');
  assert.equal(selectedExternalSource({ codex: false, minimax: false, orca: true }), 'orca');
  assert.equal(selectedExternalSource({ codex: false, minimax: false, orca: false }), 'codex');
  assert.equal(selectedExternalSource(null), 'codex');
  // 未知来源不能绕过单选：回落到第一个页签。
  assert.deepEqual(externalSourceSelection('unknown'), {
    codex: true,
    minimax: false,
    orca: false,
  });
});

test('页签状态的真值在 Rust 侧：前端那份只是镜像', async () => {
  reset();
  nextData = usageView({ external_sources: { codex: false, minimax: true, orca: false }, external: [] });
  await refreshUsage();
  assert.deepEqual(
    usage.externalSources,
    { codex: false, minimax: true, orca: false },
    '页签从后端返回的 external_sources 回填，不在前端另存一份'
  );
});

test('切页签后先持久化再刷新数据，且只选中一个来源', async () => {
  reset();
  nextData = usageView({ external_sources: { codex: false, minimax: true, orca: false }, external: [] });
  await setExternalSources({ codex: false, minimax: true, orca: false });
  assert.equal(calls.length, 2);
  assert.equal(calls[0].cmd, 'set_usage_external_sources');
  assert.deepEqual(
    calls[0].args.sources,
    { codex: false, minimax: true, orca: false },
    '切到 MiniMax 页签时只能写 MiniMax 一个 true'
  );
  assert.equal(calls[1].cmd, 'get_model_usage');
  assert.deepEqual(
    calls[1].args.external,
    { codex: false, minimax: true, orca: false },
    '重扫时只扫当前页签的来源'
  );
});

test('切页签保留各来源最近视图，缓存未命中时显示读取态而非空白', async () => {
  reset();
  const codexItem = { source: 'codex', days: [], note: null };
  const minimaxItem = { source: 'minimax', days: [], note: null };
  nextData = usageView({ external_sources: { codex: true, minimax: false, orca: false }, external: [codexItem] });
  await refreshUsage();
  assert.equal(usage.externalCache.codex?.source, 'codex', '每个来源的最近视图要按 source 留一份');
  calls.length = 0;
  nextData = usageView({ external_sources: { codex: false, minimax: true, orca: false }, external: [minimaxItem] });
  await setExternalSources({ codex: false, minimax: true, orca: false });
  assert.equal(usage.externalCache.codex?.source, 'codex', '换到别的来源后旧视图仍保留，切回可立即展示');
  assert.equal(usage.externalCache.minimax?.source, 'minimax');
  const script = windowSource.slice(
    windowSource.indexOf('<script setup>'),
    windowSource.indexOf('</script>')
  );
  assert.match(
    script,
    /usage\.externalCache\[effectiveSource\.value\]/,
    '当前来源的展示视图要回退到前端缓存，切页签不出现空白'
  );
  assert.match(template, /!activeExternal && externalBusy/, '首次读取或缓存过期重扫时要有明确的读取态');
});

test('全 false 的旧值迁移成 ChatGPT，不落成「哪个来源都不选」', async () => {
  reset();
  nextData = usageView({ external_sources: { codex: true, minimax: false, orca: false }, external: [] });
  await setExternalSources({ codex: false, minimax: false, orca: false });
  assert.equal(calls[0].cmd, 'set_usage_external_sources');
  assert.deepEqual(calls[0].args.sources, { codex: true, minimax: false, orca: false });
  assert.deepEqual(calls[1].args.external, { codex: true, minimax: false, orca: false });
});

// ④ **外部来源有自己的新鲜度窗口**，与内核那份账的 `force` 分开：后端给
// 外部来源单开了 90s 的窗口（连着开两次窗不必扫两次——MiniMax 那张表全量扫
// 要 1s 上下），命中时直接用缓存建视图；缓存缺失/过期时后端自己会扫描，所以
// 切页签不必带 externalForce，否则每次切换都会绕开缓存重复全扫。
//
// 这条在前端侧钉住三件事：开窗吃缓存、显式刷新强制重扫、切页签吃缓存
// （同时不连累内核账目强制重扫）。
test('外部来源的新鲜度窗口：开窗与切页签吃缓存，显式刷新才强制重扫', async () => {
  reset();
  nextData = usageView({ external_sources: { codex: true, minimax: false, orca: false }, external: [] });

  // ① 开窗：默认不强制——后端可以在新鲜度窗口内直接用缓存。
  await refreshUsage();
  assert.equal(calls[0].cmd, 'get_model_usage');
  assert.equal(
    calls[0].args.externalForce,
    false,
    '窗口打开不该强制外部重扫——后端有 90s 的新鲜度窗口，连着开两次窗就是两次真扫'
  );

  // ② 显式刷新：必须强制。
  reset();
  nextData = usageView({ external_sources: { codex: true, minimax: false, orca: false }, external: [] });
  await refreshUsage(null, true);
  assert.equal(
    calls[0].args.externalForce,
    true,
    '「刷新」必须要求外部来源真的重扫，否则用户看到的还是旧账'
  );

  // ③ 切页签：不强制——命中 90s 缓存秒回；未缓存/过期时后端 scan 会自动扫描。
  reset();
  nextData = usageView({ external_sources: { codex: false, minimax: true, orca: false }, external: [] });
  await setExternalSources({ codex: false, minimax: true, orca: false });
  const last = calls[calls.length - 1];
  assert.equal(last.cmd, 'get_model_usage');
  assert.equal(
    last.args.externalForce,
    false,
    '切页签不该强制外部重扫，否则每次切换都绕开 90s 缓存重复全扫'
  );
  assert.equal(last.args.force, false, '切页签只换外部来源，不连累内核账目强制重扫');
});

test('「刷新」按钮与窗口打开的 externalForce 取值不能反', () => {
  // 刷新按钮统一走 onRefresh：force 重扫，同时清掉自动重选的一次性守卫，
  // 让用户在切换失败后主动刷新还能再自动校正一次。
  assert.match(
    windowSource,
    /function onRefresh\(\) \{\s*autoReselectFor = null;\s*return withLoading\('usageRefresh', \(\) => refreshUsage\(null, true\)\);\s*\}/,
    '「刷新」按钮必须要求外部来源真重扫，并清掉自动重选守卫'
  );
  assert.equal(
    (template.match(/@click="onRefresh"/g) || []).length,
    3,
    '外层、外部标题行与无来源空态的刷新按钮都走 onRefresh'
  );
  // 脚本里 onMounted 那次：默认（不吃优待）。页面级两页签共用正文时由页面统一
  // 刷新一次（传 `auto-refresh="false"`），独立窗口保持默认真。
  assert.match(
    windowSource,
    /onMounted\(\(\) => \{\s*if \(props\.autoRefresh\) refreshUsage\(\);/,
    '窗口打开走默认：不强制外部重扫（后端的新鲜度窗口才生效）'
  );
});

test('外部工具是单选页签，只列本机已安装的来源，不再有 checkbox', () => {
  const script = windowSource.slice(
    windowSource.indexOf('<script setup>'),
    windowSource.indexOf('</script>')
  );
  assert.doesNotMatch(template, /<el-checkbox\b/, '旧的三勾选框必须删干净');
  assert.match(template, /role="tablist"[^>]*aria-label="三方工具来源"/, '三方工具要有一组页签');
  assert.equal((template.match(/role="tab"/g) || []).length, 1, '页签由 v-for 渲染，模板里只应有一枚 button');
  assert.match(
    template,
    /v-for="\(tab, index\) in availableSourceTabs"/,
    '页签由按安装情况过滤后的 availableSourceTabs 渲染'
  );
  assert.match(
    template,
    /role="tab"[\s\S]{0,1200}@click="onTabSelect\(tab\.source\)"/,
    '页签点击走 onTabSelect'
  );
  assert.match(
    template,
    /:aria-selected="effectiveSource === tab\.source \? 'true' : 'false'"/,
    '页签必须暴露 aria-selected（单选语义），并读展示层生效来源'
  );
  assert.match(template, /aria-controls="usage-external-panel"/, '页签要指向 tabpanel');
  assert.match(
    template,
    /:tabindex="effectiveSource === tab\.source \? 0 : -1"/,
    'roving tabindex：只有当前页签在 Tab 序列里'
  );
  assert.match(template, /@keydown="onTabKeydown\(\$event, index\)"/, '页签要处理方向键 / Home / End');
  assert.match(template, /id="usage-external-panel"/, 'tabpanel 必须有稳定 id');
  assert.match(template, /role="tabpanel"/, '内容区必须是 tabpanel');
  assert.match(
    template,
    /:aria-labelledby="`usage-external-tab-\$\{effectiveSource\}`"/,
    'tabpanel 要由展示层生效来源命名'
  );
  assert.match(script, /const availableSourceTabs = computed\(\(\) => installedExternalTabs\(data\.value\)\)/);
  assert.match(script, /const effectiveSource = computed\(/, '选中来源不可用时要有展示层回退');
  assert.match(script, /const externalTabs = useExternalSourceTabs\(\)/, '活动页签由 store 管理');
  assert.match(script, /externalTabs\.sync\(saved\)/, '旧设置从后端回填页签');
  assert.match(script, /externalTabs\.selectSource\(source\)/, '切换动作要走 store');
  assert.match(
    script,
    /externalSourceKeyTarget\(event\.key, index, tabs\.length\)/,
    '键盘处理要走可单测的键位映射，并按可见页签数量计算'
  );
});

test('外部工具标题栏的布局样式留在渲染它的 UsageWindow 里', () => {
  const rules = allRulesIncludingVue();
  assert.equal(
    effectiveDeclaration(['usage-external-head'], rules, 'display'),
    'flex',
    '标题栏必须是 flex：否则提示色 / 刷新按钮的 margin-left:auto 都失效'
  );
  assert.equal(
    effectiveDeclaration(['usage-external-head'], rules, 'gap'),
    '10px',
    '标题、ⓘ 与提示之间要有 10px 间距'
  );
  const h3 = rules.find((rule) => rule.selector === '.usage-external-head h3');
  assert.ok(h3, '缺少外部工具标题的专属规则');
  assert.match(h3.body, /font-size:\s*var\(--fs-subtitle\)/, '标题字号要回到块标题档');
  assert.match(h3.body, /margin:\s*0/, 'h3 默认外边距必须清掉');
  const hint = rules.find((rule) => rule.selector === '.usage-external-head .usage-section-hint');
  assert.equal(hint, undefined, '外部工具标题行说明已收进 ⓘ tooltip，不应残留死样式');
  assert.equal(
    effectiveDeclaration(['usage-external-refresh'], rules, 'margin-left'),
    'auto',
    '刷新按钮必须贴右缘'
  );
});

test('MiniMax 的未覆盖范围收进三方工具 ⓘ 说明，旧的「暂未统计」提示与常驻段落不回来', () => {
  assert.doesNotMatch(template, /暂未统计 MiniMax 工作台用量/, '旧的缺口提示必须删干净');
  assert.doesNotMatch(template, /usage-minimax-scope/, 'MiniMax 范围说明已收敛到 ⓘ tooltip，不再占常驻段落');
  const script = windowSource.slice(
    windowSource.indexOf('<script setup>'),
    windowSource.indexOf('</script>')
  );
  assert.match(
    script,
    /MiniMax 统计桌面端与命令行工具共用的本机运行时（含 Orca 启动的 MiniMax，不含本应用独立工作台）/,
    'EXTERNAL_TIP 要写清覆盖桌面端 / 命令行工具（含 Orca 启动的 MiniMax），但不含本应用自己的 MiniMax 工作台'
  );
});

test('页面说明保留按启动入口统计，每条会话只计一次，并收敛到 ⓘ tooltip', () => {
  const script = windowSource.slice(
    windowSource.indexOf('<script setup>'),
    windowSource.indexOf('</script>')
  );
  assert.match(
    script,
    /按启动入口统计，每条会话只计一次/,
    'EXTERNAL_TIP 必须明确归因口径'
  );
  assert.match(
    template,
    /:content="headTip"[\s\S]{0,160}:aria-label="headTip"/,
    '三方工具页头 ⓘ 必须绑定归因说明'
  );
  assert.doesNotMatch(
    template,
    /<span class="usage-section-hint">按启动入口统计，每条会话只计一次<\/span>/,
    '解释性口径不再作为常驻文本行重复铺在正文上方'
  );
});

test('来源覆盖：页面公共 chip + popover 只列有数据的来源，摘要只算可见来源，不含缺口与实现细节', () => {
  // 状态码 → 中文：中文只在 UI 这一层定，避免前后端各写一份。
  assert.deepEqual(
    ['exact', 'quota_only', 'no_data', 'not_installed'].map((status) =>
      coverageStatusLabel(status)
    ),
    ['精确', '仅额度', '无数据', '未安装']
  );
  assert.equal(coverageStatusLabel('something_else'), '未知');
  assert.equal(
    'coverageMissingSummary' in usageModule,
    false,
    '底部缺口行文案函数 coverageMissingSummary 必须随缺口行一起删除'
  );

  // 即使后端 detail 携带本机绝对路径或内部文件名，归一化后只保留「精确 / 仅额度」来源并用用户语言呈现。
  const rawCoverage = [
    { source: 'codex', label: 'ChatGPT', status: 'exact', detail: '检测到 Codex 数据目录：C:\\Users\\zxx\\.codex' },
    { source: 'minimax', label: 'MiniMax', status: 'exact', detail: '检测到 MiniMax 用量库：C:\\Users\\zxx\\.minimax\\v2\\sqlite\\runtime-state.sqlite' },
    { source: 'orca', label: 'Orca', status: 'exact', detail: '检测到 Orca 用量账：C:\\Users\\zxx\\AppData\\Roaming\\orca\\orca-opencode-usage.json' },
    { source: 'gemini', label: 'Gemini', status: 'quota_only', detail: '检测到 Antigravity 数据：C:\\Users\\zxx\\agy.exe' },
    { source: 'copilot', label: 'Copilot', status: 'no_data', detail: '检测到 Copilot 数据路径：~/.copilot' },
    { source: 'claude', label: 'Claude', status: 'not_installed', detail: '未检测到 Claude Code 数据路径：~/.claude' },
  ];
  const rows = normalizeCoverage(rawCoverage);
  assert.deepEqual(
    rows.map((row) => row.label),
    ['ChatGPT', 'MiniMax', 'Orca', 'Gemini'],
    '只保留实际有数据的来源，不再包含无数据（Copilot）与未安装（Claude）'
  );
  assert.deepEqual(
    rows.map((row) => row.statusLabel),
    ['精确', '精确', '精确', '仅额度']
  );
  assert.deepEqual(
    rows.map((row) => row.detail),
    [
      '计入合计',
      '桌面端与命令行工具',
      'Orca 内各 agent 用量',
      '只有套餐额度，没有逐会话用量',
    ],
    '覆盖说明必须使用用户语言，不能透传路径或内部库名'
  );
  assert.equal(
    coverageSummary(rows),
    '3 精确 · 1 仅额度',
    '公共 chip 摘要只统计可见来源'
  );
  assert.equal(
    coverageSummary(rawCoverage),
    '3 精确 · 1 仅额度',
    '即使直接传入后端原始四态数组，摘要也只统计可见来源'
  );
  assert.equal(
    coverageSummary([
      { source: 'copilot', label: 'Copilot', status: 'no_data' },
      { source: 'claude', label: 'Claude', status: 'not_installed' },
    ]),
    '',
    '没有可见来源时摘要必须为空'
  );
  assert.equal(coverageDescription('codex', 'exact'), '计入合计');
  assert.equal(coverageDescription('claude', 'not_installed'), '');
  assert.deepEqual(normalizeCoverage(null), []);
  assert.deepEqual(
    normalizeCoverage([{ source: 'broken', status: 'exact' }]),
    [],
    '缺 label 的条目无法展示，不能渲染成空行'
  );
  assert.deepEqual(
    normalizeCoverage([
      { source: 'copilot', label: 'Copilot', status: 'no_data' },
      { source: 'claude', label: 'Claude', status: 'not_installed' },
    ]),
    [],
    '只有无数据/未安装来源时归一化结果为空，触发隐藏整个 chip'
  );
  assert.equal(
    usageCoverageItems({ external_sources: { codex: true }, external: [{ source: 'codex', coverage: rawCoverage }] }).length,
    4,
    'usageCoverageItems 应从响应中提取页面级可见覆盖列表'
  );
  assert.deepEqual(
    usageCoverageItems({
      external_sources: { codex: true },
      external: [
        {
          source: 'codex',
          coverage: [
            { source: 'copilot', label: 'Copilot', status: 'no_data' },
            { source: 'claude', label: 'Claude', status: 'not_installed' },
          ],
        },
      ],
    }),
    [],
    '无可见来源时 usageCoverageItems 应返回空数组'
  );

  // note 清理：去掉正常归因实现说明与本机路径，保留真正的异常/缺口提示。
  assert.equal(
    formatExternalNote('已按启动入口排除 16 个由 Orca 启动的 Codex 会话（归 Orca 页签）。'),
    '',
    '正常的归因排除实现说明不应显示在正文'
  );
  assert.equal(
    formatExternalNote(
      '已按启动入口排除 16 个由 Orca 启动的 Codex 会话（归 Orca 页签）。 Orca 账中有 2 个 Codex 会话在本机原生账中未找到（可能已被清理或不在 90 天窗口），未排除。'
    ),
    'Orca 账中有 2 个 Codex 会话在本机原生账中未找到（可能已被清理或不在 90 天窗口），未排除。',
    '真正的未匹配警告仍须保留'
  );
  const cleanedPathNote = formatExternalNote(
    '未找到 Orca 的 OpenCode 用量文件：C:\\Users\\zxx\\AppData\\Roaming\\orca\\orca-opencode-usage.json（在 Orca 里打开一次用量页后才会生成）'
  );
  assert.doesNotMatch(cleanedPathNote, /C:\\Users|orca-opencode-usage\.json/);
  assert.match(cleanedPathNote, /尚未生成 Orca 的 OpenCode 用量记录/);

  // 位置契约：三方工具正文不再渲染覆盖块，改为页面公共页头 + 独立窗口页头。
  const extStart = template.search(/<section[^>]*class="usage-external-section"/);
  const extSection = template.slice(extStart);
  assert.doesNotMatch(
    extSection,
    /<ExternalCoverage\b/,
    '三方工具页签正文不再渲染原来的覆盖块'
  );
  assert.match(
    panelTemplate,
    /<div class="page-head">[\s\S]*?<ExternalCoverage[^>]*:items="coverageItems"[\s\S]*?<\/div>\s*<!--/,
    '用量分析页必须在页面公共页头渲染来源覆盖 chip，两个页签都可见'
  );
  const winHead = template.slice(template.indexOf('<header class="usagewin-head">'), template.indexOf('</header>'));
  assert.match(
    winHead,
    /<ExternalCoverage[^>]*v-if="!inline && coverageItems\.length"[^>]*:items="coverageItems"/,
    '独立窗口模式应在页头刷新按钮附近渲染来源覆盖 chip'
  );

  // 组件形态：紧凑 chip + popover + 仅保留可见来源样式，不再有缺口行。
  assert.match(coverageTemplate, /class="usage-coverage-chip"/, '应渲染紧凑的来源覆盖 chip 按钮');
  assert.match(coverageTemplate, /class="usage-coverage-popover"/, '点击或悬停应弹出 popover 列出各来源状态');
  assert.match(coverageTemplate, /summaryText/, 'chip 必须展示覆盖率摘要');
  assert.match(coverageTemplate, /仅精确来源计入合计/, 'popover 顶部须保留「仅精确来源计入合计」说明');
  assert.doesNotMatch(coverageTemplate, /缺口：|usage-coverage-missing/, '底部缺口行必须删除');
  assert.doesNotMatch(coverageScript, /coverageMissingSummary/, '脚本不得再引用已删除的缺口文案函数');
  assert.match(
    coverageTemplate,
    /row\.statusLabel/,
    '状态文案要读统一映射，不能在模板里写硬编码中文'
  );
  assert.match(coverageScript, /normalizeCoverage\(props\.items\)/, '覆盖组件要复用归一化函数');
  assert.match(
    coverageSource,
    /\.coverage-quota_only \.usage-coverage-status/,
    '仅额度状态要有独立样式，不能和精确混在一起'
  );
  assert.doesNotMatch(
    coverageSource,
    /\.coverage-no_data|\.coverage-not_installed|\.usage-coverage-missing/,
    '已过滤状态与已删缺口行的死样式必须清干净'
  );
  // 统计组件：不再渲染「N 个会话文件」和文件路径元信息，仅保留经清洗后的 note。
  assert.doesNotMatch(
    statsTemplate,
    /usage-source-meta|个会话文件|sourcePath|trackedFiles/,
    '统计正文不再显示会话文件数与本机路径'
  );
  assert.match(
    statsTemplate,
    /v-if="note"[\s\S]{0,80}\{\{ note \}\}/,
    '真正的异常/未匹配提示仍通过 note 显示'
  );
});

test('外部工具在详情页里是独立一块，只渲染当前页签，不与内核那份用量相加', () => {
  assert.match(template, /<h3[^>]*>三方工具<\/h3>/, '独立一块');
  // 只把当前页签的 days 交给统计组件；不合并多个来源，也不把内核的
  // `rangeSummary` 传进来——两套口径相加没有意义。
  const extStart = template.search(/<section[^>]*class="usage-external-section"/);
  assert.ok(extStart > 0, '外部工具那一块必须存在');
  const extSection = template.slice(extStart);
  assert.match(extSection, /v-if="activeExternal"/, '只渲染当前页签的来源');
  assert.match(extSection, /:days="activeExternal\.days"/, '统计组件只吃当前页签自己的日序列');
  assert.match(extSection, /:source-label="activeTab\.label"/, '来源牌必须读当前页签名');
  assert.doesNotMatch(extSection, /rangeSummary/, '外部用量不进内核那份的汇总');
  assert.doesNotMatch(extSection, /v-for="card in externalCards"/, '外部来源不再以多卡叠加的方式展示');
  // 工作台那份单独交给同一组件；两份数据源不同，互不合并。
  const kernelCall = template.slice(template.indexOf('<UsageSourceStats'), extStart);
  assert.match(kernelCall, /source-label="工作台"/, '工作台那块明确标来源');
});

// --- 外部页签的数字必须跟着时间范围走 ----------------------------------------
//
// 工作台那块（热力图 / 趋势 / 模型用量）全都跟着范围切换器走。外部工具切到
// 页签后走同一个统计组件，因此必须同样按所选范围切片，而不是把后端那份
// 90 天合计直接摆在大数字上——那样切到「今日」时数字纹丝不动。
//
// 这条判据钉的是**口径来源**：统计组件的指标卡与模型列表由「按范围切片的
// 日序列」聚合出来；父组件只把当前页签的完整日序列交给它。
test('外部页签的数字跟着时间范围走：切片、汇总与模型列表都是范围口径', () => {
  const statsScript = statsSource.slice(
    statsSource.indexOf('<script setup>'),
    statsSource.indexOf('</script>')
  );
  assert.match(
    statsScript,
    /sliceDays\(props\.days, props\.rangeDays\)/,
    '统计组件必须按当前范围切片（与工作台同一套 sliceDays）'
  );
  assert.match(statsScript, /summarizeDays\(rangeDaysView\.value\)/, '统计组件必须按当前范围汇总');
  assert.match(
    statsScript,
    /s\.tokens \/ Math\.max\(1, props\.rangeDays\)/,
    '日均用量必须用当前范围的天数做分母'
  );
  assert.match(statsTemplate, /formatTokens\(rangeSummary\.tokens\)/, '合计与环形图用范围口径');
  assert.match(statsTemplate, /v-for="\(m, index\) in listRows"/, '模型明细也用范围口径的模型表');

  // 父组件把当前页签的完整日序列交给统计组件，切片在组件内部完成。
  const extStart = template.search(/<section[^>]*class="usage-external-section"/);
  const extSection = template.slice(extStart);
  assert.match(extSection, /:days="activeExternal\.days"/, '外部页签必须把当前来源的日序列交出去');
  assert.match(extSection, /:range-days="rangeDays"/, '范围要传给统计组件');
  assert.match(extSection, /:range-text="rangeText"/, '范围文案要传给统计组件');
});

// --- 跨语言契约：模板读的每个外部字段，后端都得真有 --------------------------------
//
// 上一条只钉住「模板里出现了 activeExternal.days」，**没钉住后端真有这个字段**。
// 后端把 `days` 改名成 `total`，模板不会报任何错——`sliceDays(undefined)`
// 渲染成空账，界面看着「用量是 0」，实则字段对不上。这是**假门禁**：判据绿着，
// 功能已经坏了。
//
// 判据取「前端读的字段 ⊆ 后端结构体的字段」这一个方向：前端少读一个字段没关系
// （可能是后端多给了），但**前端读的那个字段后端必须真有**。
test('模板读的每个外部字段，后端结构体里都得真有', () => {
  const rustPath = new URL('../../src-tauri/src/usage/external/mod.rs', import.meta.url);
  const rust = readFileSync(rustPath, 'utf8');

  // 取一个结构体的 `pub <字段>:` 列表。
  function rustFields(structName) {
    const begin = rust.indexOf(`pub struct ${structName} {`);
    assert.ok(begin > 0, `后端得真有 ${structName} 结构体`);
    const body = rust.slice(begin, rust.indexOf('\n}', begin));
    const fields = new Set();
    for (const m of body.matchAll(/pub\s+(\w+)\s*:/g)) fields.add(m[1]);
    return fields;
  }

  const tool = rustFields('ExternalToolUsage');
  const model = rustFields('ExternalModelUsage');
  const day = rustFields('ExternalDayUsage');
  assert.ok(tool.has('coverage'), '后端 ExternalToolUsage 缺覆盖条字段 coverage');

  // 父模板把当前来源交给统计组件时读的字段（`activeExternal.X`）。
  const secStart = template.search(/<section[^>]*class="usage-external-section"/);
  assert.ok(secStart > 0, '外部工具那一块必须存在');
  const section = template.slice(secStart);
  const accesses = new Set(
    [...section.matchAll(/\bactiveExternal\.(\w+)/g)].map((m) => m[1])
  );
  for (const field of accesses) {
    assert.ok(
      tool.has(field),
      `模板读了 activeExternal.${field}，但后端 ExternalToolUsage 没有这个字段——` +
        '字段对不上时界面渲染成 0 且不报任何错'
    );
  }
  // 反向：后端给的关键展示字段，父模板 / 脚本必须真的用上；source_path 与
  // tracked_files 属于技术实现细节，刻意不在三方工具正文展示。
  for (const field of ['source', 'days']) {
    assert.ok(accesses.has(field), `模板没读 activeExternal.${field}——后端给了却没用`);
  }
  assert.ok(!accesses.has('source_path'), '三方工具正文不得再直接展示 activeExternal.source_path');
  assert.ok(!accesses.has('tracked_files'), '三方工具正文不得再直接展示 activeExternal.tracked_files');
  assert.match(
    windowSource,
    /formatExternalNote\(activeExternal\.value && activeExternal\.value\.note\)/,
    'activeExternal.note 必须经 formatExternalNote 清洗后再传入正文'
  );

  // 统计组件的行字段与后端结构体对齐（days → ExternalDayUsage，
  // models → ExternalModelUsage）。它们由 props 传入，模板里的变量名是 row/m。
  const statsScript = statsSource.slice(
    statsSource.indexOf('<script setup>'),
    statsSource.indexOf('</script>')
  );
  assert.match(statsScript, /summarizeDays\(rangeDaysView\.value\)/, '日序列要经 summarizeDays');
  for (const field of ['date', 'tokens', 'requests', 'models']) {
    assert.ok(day.has(field), `后端 ExternalDayUsage 缺 ${field}`);
  }
  for (const field of ['key', 'provider', 'model', 'tokens']) {
    assert.ok(model.has(field), `后端 ExternalModelUsage 缺 ${field}`);
  }
  assert.match(statsTemplate, /m\.provider/, '模型行要展示 provider');
  assert.match(statsTemplate, /m\.tokens/, '模型行要展示 tokens');
});

// --- 外部来源那一块必须滚得到 --------------------------------------------------
//
// 外部段是 `<main>` 的**最后一个**子元素。760×800 的窗口装不下「概览 + 趋势 +
// 模型明细 + 外部卡片」四段，而 `.usagewin-main` 此前是 `overflow-y: hidden`
// ——超出的那一段被整段裁掉：实测外部段的标题露在页脚上方、两张卡片只剩
// 一条边，用户永远看不到（2026-10-24 按真机几何渲染实测）。
//
// 全局 `theme.css` 里本来就有 `main { overflow-y: auto }`——主壳各面板的约定
// 就是「内容装不下就滚」。副窗这条 `hidden` 把全局约定覆盖掉了，于是新增的
// 段落直接被裁。修法是回到全局约定，而不是另发明一套滚动语义。
//
// 2026-10-28：这扇窗的内容还以 inline 模式内嵌进「用量分析」面板。那时窗口
// 定高与自己的滚动条都要退场（否则页面一条 + 内容区一条，两条滚动条抢同一份
// 内容），滚动交给面板的 `main`——两个模式各是一条契约，分别钉。
test('外部来源那一块必须滚得到：窗口模式自己滚，内嵌模式交给面板滚', () => {
  const rules = allRulesIncludingVue();

  // ① 窗口模式（`?usage=1`，默认）：`.usagewin-main` 的纵向溢出必须是 auto。
  //    判据仍走**层叠后的生效值**——别的规则再写一条 `hidden` 就盖回去了。
  //    **inline 覆盖规则的主语同样是 `.usagewin-main`**，而层叠工具看不见祖先
  //    条件（`.usagewin.viewer-shell--inline`）：不滤掉内嵌规则，工具会把只有
  //    内嵌时才生效的覆盖当成窗口模式的答案（这正是 ui/AGENTS.md §判据2 记的
  //    工具边界）。所以先只保留窗口模式下会生效的规则，再问生效值。
  const windowMode = rules.filter((r) => !r.selector.includes('viewer-shell--inline'));
  assert.equal(
    effectiveDeclaration(['main', 'usagewin-main'], windowMode, 'overflow-y'),
    'auto',
    '窗口模式下 main 装不下时必须能滚过去，否则外部来源那一段被整段裁掉、用户永远看不到'
  );

  // ② 内嵌模式（「用量分析」页）：滚动交给面板自己的 main，这一层必须显式
  //    `overflow: visible`，否则会出现两条纵向滚动条。选择器必须带
  //    `.viewer-shell--inline`，保证它只作用于内嵌实例、不污染窗口模式。
  const inlineMain = rules.find(
    (r) => r.selector === '.usagewin.viewer-shell--inline .usagewin-main'
  );
  assert.ok(
    inlineMain,
    '内嵌模式缺少 `.usagewin.viewer-shell--inline .usagewin-main` 覆盖规则',
  );
  assert.match(inlineMain.body, /overflow:\s*visible/, '内嵌时 main 不能自己滚：滚回交给面板的 main');
  assert.match(
    inlineMain.body,
    /flex:\s*none/,
    '内嵌时 main 不许被压扁（flex: none），内容要随页面自然撑高',
  );
  assert.match(
    inlineMain.body,
    /scrollbar-gutter:\s*auto/,
    '内嵌时不再预留窗口滚动条槽（那是窗口模式 scrollbar-gutter: stable 的语义）',
  );

  // 外部段确实在 main 里（不是塞在页脚之类的地方）：main 才滚得到它。
  const secStart = template.search(/<section[^>]*class="usage-external-section"/);
  const mainEnd = template.indexOf('</main>');
  assert.ok(secStart > 0, '外部来源那一块必须存在');
  assert.ok(secStart < mainEnd, '外部来源那一块必须在 main 里，滚 main 才滚得到它');
});

// --- 每块数据都要说清是哪个来源的 ----------------------------------------------
//
// 这屏同时摆着**两套账**：本壳内核的用量，与外部工具页签的用量。
// 两边名字都带「MiniMax」时（内核自己也在调 MiniMax 的模型），用户分不清
// 哪一行是谁的账——2026-10-24 用户就是这么问的。所以每一块都得挂来源牌：
// 工作台那几块挂「工作台」，外部页签那几块挂当前页签名（ChatGPT / MiniMax /
// Orca）。统计组件按 `sourceLabel` 渲染，不写死来源词。
test('每块数据都标了来源：工作台牌与外部页签名都来自 sourceLabel', () => {
  const chips = statsTemplate.split('class="usage-source-chip"').slice(1);
  assert.ok(
    chips.length >= 3,
    `热力图 / 按天趋势 / 模型用量都得挂来源牌，只挂了 ${chips.length} 枚`
  );
  for (const part of chips) {
    const chip = part.slice(0, part.indexOf('</span>'));
    assert.match(chip, /\{\{\s*sourceLabel\s*\}\}/, '来源牌必须读 sourceLabel，不能写死');
  }

  // 工作台明确传「工作台」牌；外部页签传当前页签名。
  assert.match(template, /source-label="工作台"/, '工作台那块必须标明来源');
  assert.match(
    template,
    /:source-label="activeTab\.label"/,
    '外部页签的来源牌必须读当前页签名（ChatGPT / MiniMax / Orca）'
  );

  // 行的悬停说明也要带来源：外部行说明是哪个页签的，工作台行说明是工作台的
  // provider。模型名 title 由 sourceLabel 拼出，provider 仍单独一列。
  assert.match(
    statsTemplate,
    /:title="`\$\{sourceLabel\} · \$\{m\.key\}`"/,
    '模型行的模型名悬停说明必须带来源名'
  );
  assert.match(
    statsTemplate,
    /:title="`服务商：\$\{m\.provider\}`"/,
    '模型行的 provider 悬停说明存在'
  );
});

// --- 工作台与外部页签共用同一套正文 ------------------------------------------
//
// 2026-12-06 用户要求外部工具从三个勾选框改成三个页签，页签下沿用现有指标卡、
// 活跃热力图与按天趋势。最省维护也最不容易漂的做法是让两边共用
// `UsageSourceStats`：模板只写一份，口径只有一份。
//
// 三条钉：
//  ① **页签单选**：外部只渲染当前来源，不把多个工具叠在一张卡里。
//  ② **两个入口共用组件**：工作台一处、当前页签一处，不另抄一套模板。
//  ③ **组件不写死来源名**：工作台 / ChatGPT / MiniMax / Orca 都从 sourceLabel 来。
test('工作台与外部页签共用同一套正文，切换只换来源不叠加', () => {
  // 模板里只有两处统计组件：工作台一处、当前外部页签一处。
  const statsCalls = template.match(/<UsageSourceStats\b/g) || [];
  assert.equal(statsCalls.length, 2, '两处都要用同一个统计组件，不能各写一套模板');
  // 外部只渲染当前页签的那一份，不 v-for 多个来源。
  const extStart = template.search(/<section[^>]*class="usage-external-section"/);
  const extSection = template.slice(extStart);
  assert.match(extSection, /v-if="activeExternal"/, '外部只展示当前页签');
  assert.doesNotMatch(extSection, /v-for="src in externalList"/, '外部来源不许叠加展示');
  assert.doesNotMatch(template, /externalCards|externalModels/, '旧的多来源合并模板必须删干净');
  // 组件本身不写死「工作台 / 外部工具」：来源由 sourceLabel 传入。
  assert.doesNotMatch(statsTemplate, /工作台|外部工具/, '统计组件不写死来源名');
  assert.match(statsTemplate, /\{\{\s*sourceLabel\s*\}\}/, '来源牌必须读 sourceLabel');
});

// --- 模型明细全部展示，不出内部纵向滚动条 ------------------------------------
//
// 2026-10-25 用户提的：「模型详细展示这里让 UI 全部展示，不出内部的纵向滚动条，
// 下方的 agent 数据也是这样处理」。起因是实测截图：模型列表右侧有一条**内嵌**
// 滚动条，列表只露出前 9 行（最后一行「gpt-6.1-sol」被切），而窗口右侧同时还有
// 外层那条——两条滚动条抢同一份内容，用户分不清该拖哪条。
//
// 内层滚动条是怎么长出来的（机制；判据要能造出它要杀的那个行为）：
//   ① `.usage-model-section`（`.usagewin-main` 的纵向 flex 子项）此前是
//      `flex: 1 1 0` + `min-height: 252px`：basis 为 0、下限又被钉在 252px，
//      内容一多这一段就只剩 252px。
//   ② `.usage-models` 是 `overflow: hidden` 的盒子——**滚动容器的 min-content
//      高度按 0 算**，于是它上面那一段的自动最小尺寸塌成 0，整段被压扁。
//   ③ `.usage-model-list` 再自带 `overflow-y: auto`，内容就在自己容器里滚。
//
// 三条钉：列表自己不滚；中间那层不许是 `overflow: hidden`；模型段不许有固定
// 高度下限。外层 `.usagewin-main` 仍必须能滚——那条由「外部来源那一块必须滚得
// 到」钉住（现在它是这一屏唯一的纵向滚动条）。
test('模型明细全部展示：列表不自带纵向滚动条，由外层统一滚', () => {
  const rules = allRulesIncludingVue();

  const listOverflow = effectiveDeclaration(['usage-model-list'], rules, 'overflow-y');
  assert.ok(
    listOverflow === null || listOverflow === 'visible',
    `模型明细列表不许自己滚——现在 overflow-y=${listOverflow}，` +
      '用户看到的是一条内嵌滚动条，而窗口右侧还有外层那条'
  );
  assert.equal(
    effectiveDeclaration(['usage-model-list'], rules, 'max-height'),
    null,
    '模型明细列表不许有高度上限——那会把它压回「自己滚」的形状'
  );

  assert.notEqual(
    effectiveDeclaration(['usage-models'], rules, 'overflow'),
    'hidden',
    '模型区不许是 overflow: hidden——它是滚动容器，min-content 高度按 0 算，' +
      '整段会被压扁、底部被裁'
  );

  assert.equal(
    effectiveDeclaration(['usage-model-section'], rules, 'min-height'),
    null,
    '模型段不许有固定高度下限（min-height）——那一层下限正是把整段钉在一个小' +
      '高度上、内容被压进内层滚动条的那只手'
  );

  // `min-height: auto`（自动最小尺寸）**托不住**被压扁：它按 **min-content** 算，
  // 而外部那段里有百分比高度的日柱条，min-content 高度偏小，那一段照样被压扁
  // （实测 clientHeight 349 / scrollHeight 480）。真正管用的是 `flex-shrink: 0`。
  assert.equal(
    effectiveDeclaration(['usage-section'], rules, 'flex-shrink'),
    '0',
    'main 里各段都不许被压扁——内容超出一屏时由 main 自己滚，而不是把某一段挤成' +
      '「内容比盒子高」（那一段的内容于是溢出盒子、撞上下一段）'
  );
  assert.equal(
    effectiveDeclaration(['usage-model-section'], rules, 'flex'),
    '1 0 auto',
    '模型段的 flex 必须是「1 0 auto」：有富余时吸收（圆环保持垂直居中），超出一屏时' +
      '不许被压扁。basis 用 0 会让这一段的基准高度变成 0，撑不住'
  );
});

// --- 外部页签沿用工作台的热力图 / 趋势表现 ------------------------------------
//
// 2026-12-06 用户要求：外部工具改成三页签后，页签下沿用现有指标卡、活跃热力图
// 与按天趋势。实现上直接复用 UsageSourceStats，因此这三块的表现（限宽柱、
// hover 浮层、分级热力图）不会再和上方工作台各走一套。
test('外部页签沿用工作台的指标卡、活跃热力图与按天趋势', () => {
  for (const marker of ['usage-overview-stats', 'usage-heatmap', 'usage-trend', 'usage-donut']) {
    assert.ok(statsTemplate.includes(marker), `统计组件应包含 ${marker}`);
  }
  const statsScript = statsSource.slice(
    statsSource.indexOf('<script setup>'),
    statsSource.indexOf('</script>')
  );
  assert.match(statsScript, /heatLevels\(days\)/, '热力图分级要复用 usage.js');
  assert.match(
    statsScript,
    /stackTrend\(rangeDaysView\.value, rangeModels\.value\)/,
    '趋势要复用 stackTrend'
  );
  // 趋势柱仍是限宽 14px + hover 浮层，和工作台同一个组件同一条规则。
  const rules = allRulesIncludingVue();
  assert.equal(
    effectiveDeclaration(['usage-trend-seg'], rules, 'max-width'),
    '14px',
    '趋势柱要限宽居中，否则 7 天时一根柱拉满'
  );
  assert.match(statsTemplate, /class="usage-tip"/, '趋势 hover 浮层仍在');
});

test('按天趋势为纵轴大数字与旋转日期留出余量', () => {
  const statsScript = statsSource.slice(
    statsSource.indexOf('<script setup>'),
    statsSource.indexOf('</script>')
  );
  assert.match(statsTemplate, /class="usage-trend-y-sizer"[^>]*>\{\{ yAxisSizer \}\}/, '纵轴要有与刻度同字体的占位，宽度按最长刻度自适应');
  assert.match(statsScript, /const yAxisSizer = computed/, '纵轴占位取全部刻度里的最长文案');
  assert.match(
    statsTemplate,
    /clamp\(24px, \$\{t\.position\}%, calc\(100% - 24px\)\)/,
    '旋转日期要用 24px 安全边距钳制在绘图区内，避免窄卡片贴边/裁字'
  );
  const rules = allRulesIncludingVue();
  assert.equal(
    effectiveDeclaration(['usage-trend'], rules, 'grid-template-columns'),
    'max-content minmax(0, 1fr)',
    '纵轴列必须按数字宽度自适应，不再固定 44px 把大数字挤到卡片边'
  );
  assert.equal(
    effectiveDeclaration(['usage-trend-y'], rules, 'width'),
    null,
    '纵轴不能再写死宽度'
  );
  assert.equal(effectiveDeclaration(['usage-trend-x'], rules, 'height'), '40px', '底部日期带要留够高度');
  assert.equal(
    effectiveDeclaration(['usage-trend-x-label'], rules, 'bottom'),
    '14px',
    '旋转日期离卡片底边要留出安全余量'
  );
  assert.equal(effectiveDeclaration(['usage-trend-plot'], rules, 'height'), '164px', '绘图区为上下轴标签留出空间');
});

test('独立窗口的外部来源标题行有独立的立即刷新入口（页面页签由外层页头刷新）', () => {
  const externalPart = template.slice(template.search(/<section[^>]*class="usage-external-section"/));
  assert.match(externalPart, /class="usage-external-refresh"/, '独立窗口的刷新按钮要落在外部来源标题行');
  // external 页签已经有外层「三方工具」刷新按钮：内部这颗必须收起，避免双刷新。
  const refreshAt = externalPart.indexOf('class="usage-external-refresh"');
  const refreshTag = externalPart.slice(
    externalPart.lastIndexOf('<el-button', refreshAt),
    externalPart.indexOf('>', refreshAt) + 1
  );
  assert.match(
    refreshTag,
    /v-if="part !== 'external'"/,
    'external 下内部刷新按钮必须收起，页面只保留外层页头那一颗'
  );
  assert.match(
    externalPart,
    /title="立即重新扫描当前三方工具的最新记录"/,
    '按钮说明要写清刷新的是当前三方工具记录'
  );
  // 与顶部全局刷新同一条链：force 重扫（external 传 null = 用后端已保存的来源）。
  assert.match(
    externalPart,
    /@click="onRefresh"/,
    '外部刷新也要走 onRefresh（force 重扫并重置自动重选守卫）'
  );
  // 两颗刷新按钮（外层页头 / 独立窗口的外部标题行）读同一个 loading 真值，
  // 不许一个用 usage.loading、另一个用 isLoading('usageRefresh')。
  assert.match(
    windowSource,
    /const refreshBusy = computed\(\(\) => usage\.loading \|\| isLoading\('usageRefresh'\)\)/,
    '刷新 button 的 loading 必须先归一到同一个真值'
  );
  assert.equal(
    (template.match(/:loading="refreshBusy"/g) || []).length,
    3,
    '外层、外部标题行与无来源空态的刷新按钮都要绑定 refreshBusy'
  );
});

test('并发刷新：后到的旧响应不能覆盖新结果，也不能把页签回填成旧的', async () => {
  reset();
  const original = core.invoke;
  const pending = [];
  core.invoke = (cmd) => new Promise((resolve) => pending.push(resolve));
  try {
    const first = refreshUsage(); // 旧偏好（窗口首刷）
    const second = refreshUsage({ codex: false, minimax: true, orca: false }, true);
    assert.equal(pending.length, 2, '两次请求都应发出');
    // 后发起的先回，先发起的后回：结果必须是后发起那份。旧响应故意用
    // 另一个来源（ChatGPT/codex），否则全 false 归一成 codex 后会与新响应
    // 相同，断言就退化成「两个值一样也算过」。
    pending[1](usageView({
      external_sources: { codex: false, minimax: true, orca: false },
      external: [],
    }));
    await second;
    pending[0](usageView({
      external_sources: { codex: true, minimax: false, orca: false },
      external: [],
    }));
    await first;
    assert.deepEqual(
      usage.externalSources,
      { codex: false, minimax: true, orca: false },
      '旧响应不得把页签状态冲回去（没有请求序号时这里会退回 codex）'
    );
    assert.equal(usage.data.external_sources.minimax, true, '数据也必须是新请求那份');
    assert.equal(usage.loading, false, '最新一次结束后 loading 必须收起');
  } finally {
    core.invoke = original;
  }
});

test('切页签失败时活动页签与镜像都回滚，不假装已保存', async () => {
  reset();
  const original = core.invoke;
  const tabs = useExternalSourceTabs();
  tabs.sync({ codex: false, minimax: true, orca: false });
  usage.externalSources = { codex: false, minimax: true, orca: false };
  core.invoke = (cmd) => {
    calls.push({ cmd });
    if (cmd === 'set_usage_external_sources') {
      return Promise.reject(new Error('磁盘只读'));
    }
    return Promise.resolve(nextData);
  };
  try {
    await assert.rejects(tabs.selectSource('orca'), /磁盘只读/);
    assert.equal(tabs.activeSource.value, 'minimax', '活动页签要退回切换前的来源');
    assert.deepEqual(
      usage.externalSources,
      { codex: false, minimax: true, orca: false },
      '前端镜像不能停在未落盘的新来源上'
    );
    assert.equal(calls[0].cmd, 'set_usage_external_sources');
    assert.equal(calls.length, 1, '落盘失败时不该继续重扫');
  } finally {
    core.invoke = original;
  }
});

test('概览请求在详情刷新后发起，两个结果和加载状态各自结算', async () => {
  const original = core.invoke;
  const now = Date.now;
  const pending = [];
  Date.now = () => now() + 60_001;
  core.invoke = (cmd, args) => new Promise((resolve) => pending.push({ args, resolve }));
  try {
    const detail = refreshUsage();
    const summary = loadUsageSummary();
    await Promise.resolve();
    assert.equal(pending.length, 2);
    assert.deepEqual(pending[1].args.external, { codex: false, minimax: false, orca: false });
    pending[0].resolve(usageView({ today_tokens: 12, external_sources: { codex: true, minimax: false, orca: false } }));
    await detail;
    assert.equal(usage.loading, false, '摘要仍在途也要结束详情加载');
    pending[1].resolve(usageView({ today_tokens: 9 }));
    await summary;
    assert.equal(usage.data.today_tokens, 12);
    assert.equal(usage.data.external_sources.codex, true);
    assert.equal(usageSummary.data.today_tokens, 9);
  } finally {
    core.invoke = original;
    Date.now = now;
  }
});

// --- 三个来源页签的品牌手写体与品牌色 ------------------------------------------
//
// 2026-12-06 用户要求：ChatGPT / MiniMax / Orca 三个来源页签改用手写体，并各用
// 厂商品牌色显示文字。只挂这三个页签，页面级「套餐与工作台 / 三方工具」不换。
// 选中态不能再用深色主色底 + 白字——品牌色文字在深底上会失去对比；改成品牌色
// 淡底 + 品牌色描边，亮暗两套主题的文字对比度都要 ≥ 4.5:1。
test('三方工具来源页签用品牌手写体：三个来源各有标识类、品牌 token 与可读的选中态', () => {
  // 模板：来源标识类由 tab.source 派生（codex / minimax / orca），active 仍在；
  // 手写体只挂在这三个页签身上（全局 .source-brand-wordmark），页面级页签不换。
  assert.match(
    template,
    /:class="\{[\s\S]{0,120}'source-brand-wordmark': true,[\s\S]{0,120}\['usage-source-tab--' \+ tab\.source\]: true,[\s\S]{0,120}active: effectiveSource === tab\.source,/,
    '三个来源页签要有各自的来源标识类与手写体类，同时保留 active 选中态'
  );

  const rules = allRulesIncludingVue();
  const wordmark = rules.find((rule) => rule.selector === '.source-brand-wordmark');
  assert.ok(wordmark, '缺少来源页签手写体类');
  assert.match(
    wordmark.body,
    /font-family:\s*var\(--font-hand\)/,
    '页签文字要复用全局手写体 --font-hand'
  );
  assert.match(
    wordmark.body,
    /letter-spacing:\s*0\.02em/,
    '手写体字距要与 MiniMax / DeepSeek / Gemini 品牌字标一致'
  );

  // 局部变量在无回退时会被门禁判成静默失效；生产 CSS 统一给 --text-secondary 回退。
  const brandRef = String.raw`var\(--source-brand(?:, var\(--text-secondary\))?\)`;

  const base = rules.find((rule) => rule.selector === '.usage-source-tab');
  assert.ok(base, '缺少来源页签基础规则');
  assert.match(base.body, /background:\s*transparent/, '未选中态保持透明底');
  assert.match(base.body, new RegExp(`color:\\s*${brandRef}`), '未选中态文字用品牌色');

  const sources = [
    ['codex', '--brand-openai-text'],
    ['minimax', '--brand-minimax-text'],
    ['orca', '--brand-wordmark'],
  ];
  for (const [source, token] of sources) {
    const rule = rules.find((item) => item.selector === `.usage-source-tab--${source}`);
    assert.ok(rule, `缺少 ${source} 来源标识类的样式`);
    assert.match(
      rule.body,
      new RegExp(`--source-brand:\\s*var\\(${token}\\)`),
      `${source} 页签的文字色要读 ${token}`
    );
  }

  const active = rules.find((rule) => rule.selector === '.usage-source-tab.active');
  assert.ok(active, '缺少选中态规则');
  assert.match(active.body, new RegExp(`color:\\s*${brandRef}`), '选中态文字仍是品牌色');
  assert.match(
    active.body,
    new RegExp(`background:\\s*color-mix\\(in srgb, ${brandRef} 12%, var\\(--surface\\)\\)`),
    '选中态底是品牌色 12% 淡底'
  );
  assert.match(
    active.body,
    new RegExp(`border-color:\\s*color-mix\\(in srgb, ${brandRef} 55%, transparent\\)`),
    '选中态要用品牌色描边'
  );
  assert.doesNotMatch(
    active.body,
    /--primary-bg|--primary-text/,
    '选中态不能退回深色主色底 + 白字，否则品牌色文字会失去对比'
  );

  const themeSource = readFileSync(new URL('../src/theme.css', import.meta.url), 'utf8');
  const darkMatch = themeSource.match(/\nhtml\.dark\s*\{([\s\S]*?)\n\}/);
  assert.ok(darkMatch, 'theme.css 缺少 html.dark 块');
  const dark = darkMatch[1];
  // 浅色档拆成两个 `:root` 块（基础 token 与 Element Plus 覆写），整段都算浅色。
  const light = themeSource.slice(0, darkMatch.index);
  const declaration = (block, name) => block.match(new RegExp(`${name}:\\s*([^;]+);`))?.[1].trim();

  // 两套主题都有品牌文字 token；Orca 复用既有的 --brand-wordmark。
  for (const token of ['--brand-openai-text', '--brand-minimax-text', '--brand-wordmark']) {
    assert.match(declaration(light, token) || '', /^#[0-9a-f]{6}$/i, `${token} 缺浅色定义`);
    assert.match(declaration(dark, token) || '', /^#[0-9a-f]{6}$/i, `${token} 缺暗色定义`);
  }

  // 对比度：未选中是品牌色文字压在页签条的 --el-fill-color-light 上；选中态压在
  // 12% 品牌色 + 88% --surface 的淡底上。亮 / 暗都必须 ≥ 4.5:1。
  const rgb = (hex) => [1, 3, 5].map((index) => parseInt(hex.slice(index, index + 2), 16));
  const channel = (value) => {
    const v = value / 255;
    return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  };
  const luminance = (hex) => {
    const [r, g, b] = rgb(hex).map(channel);
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const ratio = (a, b) => {
    const la = luminance(a);
    const lb = luminance(b);
    return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
  };
  const mix = (fg, bg, percent) =>
    '#' +
    rgb(fg)
      .map((value, index) =>
        Math.round(value * percent + rgb(bg)[index] * (1 - percent))
          .toString(16)
          .padStart(2, '0')
      )
      .join('');

  for (const [label, block] of [
    ['浅色', light],
    ['暗色', dark],
  ]) {
    const fill = declaration(block, '--el-fill-color-light');
    const surface = declaration(block, '--surface');
    for (const token of ['--brand-openai-text', '--brand-minimax-text', '--brand-wordmark']) {
      const fg = declaration(block, token);
      assert.ok(
        ratio(fg, fill) >= 4.5,
        `${label} ${token} 未选中态对比度 ${ratio(fg, fill).toFixed(2)}:1 不足 4.5:1`
      );
      const selectedBg = mix(fg, surface, 0.12);
      assert.ok(
        ratio(fg, selectedBg) >= 4.5,
        `${label} ${token} 选中态对比度 ${ratio(fg, selectedBg).toFixed(2)}:1 不足 4.5:1`
      );
    }
  }
});
