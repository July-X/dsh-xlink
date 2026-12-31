// 「用量分析」面板（2026-10-28 用户要求）与它牵动的窗口 / 概览改造。
//
// 这件事有四块彼此独立的契约，单看任何一块都发现不了回归：
//   ① 侧栏多了一格菜单，App.vue 要把它注册成可切换的面板；
//   ② 新面板的版面顺序（套餐在上、模型用量在下）与 inline 内嵌形态；
//   ③ 概览页只留「今日用量」一个读数，旧入口与旧样式必须删干净；
//   ④ 两扇独立窗口的**界面入口**移除了，但组件、Rust 命令、capability 与
//      `main.js` 的窗口路由一个都不许跟着删（仓库先例：入口隐藏 ≠ 能力删除）。
//
// 判据纪律（ui/AGENTS.md §判据怎么写）：
//   · 扫模板不扫全文——模板里的中文注释经常原样引用被判据的词，`templateOf`
//     先剥 HTML 注释再判；脚本侧同样先剥块注释与行注释。
//   · 样式读层叠后的生效值，不读原始子串；工具读不到的祖先条件
//     （`.usagewin.viewer-shell--inline …`）改读剥注释后的规则原文。
//   · 钉结构事实不钉字面量：标题栏按「开标签里三个属性同在」判，菜单按
//     「分组内 id 顺序」判，不数 `</div>`、不复述整段源码。
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  allRulesIncludingVue,
  effectiveDeclaration,
  ruleBlocks,
  stripComments,
} from './lib/css-cascade.mjs';

const read = (rel) => readFileSync(new URL(`../src/${rel}`, import.meta.url), 'utf8');
const readRoot = (rel) => readFileSync(new URL(`../../${rel}`, import.meta.url), 'utf8');

/** `.vue` 的模板块，HTML 注释已剥；收尾边界取 `<style`（文件可能没有 scoped 块）。 */
function templateOf(src) {
  const start = src.indexOf('<template>');
  assert.ok(start >= 0, '找不到 <template>');
  const styleAt = src.indexOf('<style', start);
  const end = styleAt > start ? styleAt : src.length;
  return src.slice(start, end).replace(/<!--[\s\S]*?-->/g, '');
}

/** 脚本 / 样式侧的注释（块注释 + 整行行注释），用于「不再出现某标识符」类判据。 */
function commentless(src) {
  return src
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/^[ \t]*\/\/.*$/gm, '');
}

/** `<tag …>` 开标签：判「哪几个属性同属一个元素」时按它取，不按整段文本。 */
function openTagAt(text, tagName, from = 0) {
  const at = text.indexOf(`<${tagName}`, from);
  assert.ok(at >= 0, `找不到 <${tagName}> 开标签`);
  const end = text.indexOf('>', at);
  assert.ok(end > at, `<${tagName}> 开标签没有收尾`);
  return { at, tag: text.slice(at, end + 1) };
}

/** 页面级页签的 tabpanel 正文（从 panel 开标签到下一个 panel / 根容器收尾）。 */
function pagePanel(tpl, id) {
  const start = tpl.indexOf(`id="usage-page-panel-${id}"`);
  assert.ok(start >= 0, `找不到 ${id} 页签正文`);
  const next = id === 'subscription'
    ? tpl.indexOf('id="usage-page-panel-workbench"', start)
    : id === 'workbench'
      ? tpl.indexOf('id="usage-page-panel-external"', start)
      : id === 'external'
        ? tpl.indexOf('id="usage-page-panel-accounts"', start)
        : tpl.indexOf('</section>', start);
  assert.ok(next > start, `${id} 页签正文没有收尾`);
  return tpl.slice(start, next);
}

// --- ① 侧栏与面板注册 -------------------------------------------------------

test('侧栏「工作台」组包含概览、会话与用量分析，且用量图标是 TrendCharts', () => {
  const sidebar = read('shell/SideBar.vue');
  // MENU_GROUPS 的文本块（到下一段注释为止）。剥块注释后按组切——只查全文里
  // 出现过「用量分析」是假绿：菜单项被挪到别的分组、或挂成条件项都拦不住。
  const groups = stripComments(
    sidebar.slice(sidebar.indexOf('const MENU_GROUPS'), sidebar.indexOf('// 桌面端版本号')),
  );
  const workbench = groups.slice(groups.indexOf("label: '工作台'"), groups.indexOf("label: '资源'"));
  assert.ok(workbench.length > 0, '找不到「工作台」分组');
  const ids = [...workbench.matchAll(/\bid:\s*'([\w-]+)'/g)].map((m) => m[1]);
  assert.deepEqual(ids, ['overview', 'sessions', 'usage']);
  assert.match(workbench, /id: 'usage', label: '用量分析', icon: PAGE_ICONS\.usage/);
  // 图标只登记在 shell/pageIcons.js（侧栏与页头共用一份），并按名从 EP 图标库
  // 导入：漏 import 时模板把它求值成 undefined，菜单项没有图标且不报错。
  assert.match(sidebar, /import \{ PAGE_ICONS \} from '\.\/pageIcons\.js';/);
  const icons = read('shell/pageIcons.js');
  assert.match(
    icons,
    /import \{[\s\S]*?\bTrendCharts\b[\s\S]*?\} from '@element-plus\/icons-vue'/,
    'TrendCharts 必须从 @element-plus/icons-vue 导入',
  );
  assert.match(icons, /usage: TrendCharts/, 'PAGE_ICONS 里 usage 要映射到 TrendCharts');
});

test('App.vue 注册 usage 面板；概览刷新不等同于用量页刷新', () => {
  const app = read('App.vue');
  assert.match(app, /import UsageAnalysisPanel from '\.\/usage\/UsageAnalysisPanel\.vue';/);
  assert.match(app, /const PANELS = \{[\s\S]*?\busage: UsageAnalysisPanel,/);
  const refresh = app.slice(
    app.indexOf('function refreshActivePanelData'),
    app.indexOf('watch(() => store.activePanel'),
  );
  // 概览的「今日用量」仍立即对账。
  assert.match(refresh, /loadUsageSummary\(\)/, '切回概览时没有触发用量摘要刷新');
  // 但用量分析页**不能**走这条：`loadUsageSummary()` 是概览口径（显式
  // `external:false`），会把内嵌 UsageWindow 已加载的外部来源整块覆盖掉
  // （2026-10-28 评审实锤：切回页面且超过 TTL 后外部用量静默消失）。
  assert.doesNotMatch(refresh, /activePanel === 'usage'/, '用量页不得复用概览的摘要刷新');
  // 用量页进入时的重扫：页面统一发起一次（两个页签同时挂载，各自 onMounted
  // 会扫两遍）。独立窗口仍由自己 onMounted 全量重扫。
  assert.match(
    read('usage/UsageAnalysisPanel.vue'),
    /onMounted\(\(\) => \{\s*refreshUsage\(\);\s*\}\);/,
    '用量页进入时必须统一全量重扫一次',
  );
  assert.match(
    read('usage/UsageWindow.vue'),
    /onMounted\(\(\) => \{\s*if \(props\.autoRefresh\) refreshUsage\(\);/,
    '独立窗口仍须在挂载时全量重扫；内嵌实例由页面统一刷新（autoRefresh=false）',
  );
});

// --- ② 新面板的版面与内嵌形态 ------------------------------------------------

test('两个内核共用同一页：套餐卡与模型用量卡都常驻，不按内核分叉', () => {
  // 2026-11-07 用户要求：内核维度是控件的属性，不是页面的属性。这一页的数据与
  // 内核无关（套餐额度五张卡两个内核下完全一样，模型用量读的是壳自己记的账），
  // 所以整页不读内核状态，也不按内核分叉。
  const panel = read('usage/UsageAnalysisPanel.vue');
  const tpl = templateOf(panel);
  // 套餐卡是壳自己的云端额度（凭据由壳维护），与选中的内核无关，两个内核同一份。
  assert.match(tpl, /<SubscriptionUsageCard\s*\/>/, '套餐卡必须常驻且不按内核分叉');
  assert.doesNotMatch(tpl, /<SubscriptionUsageCard v-else/, '套餐卡不该被 v-if/v-else 换掉');
  // 模型用量：两张卡壳（工作台用量 / 三方工具），内嵌的 UsageWindow 各一份。
  assert.equal((tpl.match(/<div class="card usage-model-card">/g) || []).length, 2, '工作台用量与三方工具页签各有一张模型用量卡壳');
  assert.equal((tpl.match(/<UsageWindow\b/g) || []).length, 2, '模型用量恒定内嵌，工作台用量与三方工具各一份');
  assert.match(tpl, /<UsageWindow inline part="workbench"/, '工作台用量页签渲染工作台正文');
  assert.match(tpl, /<UsageWindow inline part="external"/, '三方工具页签只渲染外部工具正文');
  assert.doesNotMatch(tpl, /isMcode/, '这一页不许再按内核状态分叉');
  assert.doesNotMatch(
    commentless(panel.slice(0, panel.indexOf('<template>'))),
    /instanceStore/,
    '公共页不读内核状态',
  );
  // 外部工具已改成 ChatGPT / MiniMax / Orca 三个页签，MiniMax 页签读的是
  // 桌面端与 mcode CLI 共用的本机运行时库，不再有「暂未统计 MiniMax 工作台
  // 用量」的缺口提示。
  assert.doesNotMatch(tpl, /暂未统计 MiniMax 工作台用量/, '缺口提示必须删干净');
  assert.doesNotMatch(tpl, /MiniMax Desktop 仅统计桌面端应用本身的数据/, '旧口径说明必须删干净');
  assert.doesNotMatch(tpl, /mcodeExperience/, '这一页不再按 MiniMax 体验开关显示缺口说明');
  assert.doesNotMatch(tpl, /当前实例用量暂不可用/, '整块占位已降级成一行说明');
});

test('用量分析页：「套餐额度」与「工作台用量」各自独立成页签，模型用量以 inline 内嵌', () => {
  const tpl = templateOf(read('usage/UsageAnalysisPanel.vue'));
  assert.match(tpl, /<section class="panel usage-analysis-panel">/);
  // 页头沿用页面原语：标题与说明同属 `.page-head__text`（与其余面板同一结构
  // 契约，designAlignment 的深度判据也会覆盖这个文件）。
  assert.match(tpl, /class="page-head__text"/);
  assert.match(tpl, /<h1 class="page-title">用量分析<\/h1>/);
  // 说明收进标题旁可聚焦的 ⓘ，不再是常驻 page-desc（Kami 合同 §3.1）。
  assert.match(tpl, /class="head-tip-icon"[^>]*tabindex="0"[^>]*:aria-label="PAGE_DESC"/);
  // 新版面：套餐卡与工作台用量分属两个独立的页面级页签。
  const subscription = pagePanel(tpl, 'subscription');
  openTagAt(subscription, 'SubscriptionUsageCard');
  assert.doesNotMatch(subscription, /<UsageWindow\b/, '套餐额度页签不应包含 UsageWindow');

  const workbench = pagePanel(tpl, 'workbench');
  assert.doesNotMatch(workbench, /<SubscriptionUsageCard\b/, '工作台用量页签不应包含套餐额度卡');
  const win = openTagAt(workbench, 'UsageWindow');
  // 模型用量走 inline 内嵌：不带窗口标题（那会再画一条窗口 chrome），且确实
  // 被包在一张卡里（卡提供表面与描边）。
  assert.match(win.tag, /\binline\b/, 'UsageWindow 必须以 inline 模式内嵌');
  assert.match(win.tag, /\bpart="workbench"/, '工作台页签只渲染工作台正文');
  assert.doesNotMatch(win.tag, /\btitle=/, '内嵌形态不该再传独立窗口标题');
  const modelCard = workbench.lastIndexOf('<div', win.at);
  assert.ok(modelCard > 0, '模型用量应包在卡片容器里');
  const modelCardTag = workbench.slice(modelCard, workbench.indexOf('>', modelCard) + 1);
  assert.match(modelCardTag, /class="card usage-model-card"/);
});

// --- ②b 页面级页签：语义、默认值、键盘与内容分离 -----------------------------

test('页面级四页签：默认「套餐额度」，tab/tabpanel 语义与键盘导航齐全', () => {
  const src = read('usage/UsageAnalysisPanel.vue');
  const tpl = templateOf(src);
  const script = src.slice(src.indexOf('<script setup>'), src.indexOf('</script>'));
  // 顺序即页签顺序；默认第一个（不是靠模板里写死 v-show 的值碰巧一致）。
  assert.match(
    script,
    /const PAGE_TABS = \[\s*\{ id: 'subscription', label: '套餐额度' \},\s*\{ id: 'workbench', label: '工作台用量' \},\s*\{ id: 'external', label: '三方工具' \},\s*\{ id: 'accounts', label: 'AI 账号' \},\s*\];/,
    '四个页面级页签的名字与顺序固定为「套餐额度」→「工作台用量」→「三方工具」→「AI 账号」',
  );
  assert.match(script, /const activeTab = ref\(PAGE_TABS\[0\]\.id\)/, '默认打开第一个页签');
  // 页签条在页头之后、正文之前：页面级页签，不是卡片内子页签。
  const tabsAt = tpl.indexOf('class="page-tabs"');
  const firstPanelAt = tpl.indexOf('id="usage-page-panel-subscription"');
  assert.ok(tabsAt > tpl.indexOf('class="page-head"'), '页签条必须在页头之后');
  assert.ok(tabsAt < firstPanelAt, '页签条必须在正文之前');
  assert.match(tpl, /role="tablist"[\s\S]{0,120}aria-label="用量分析页签"/);
  assert.match(tpl, /v-for="\(tab, index\) in PAGE_TABS"[\s\S]{0,700}role="tab"/);
  assert.match(tpl, /:aria-selected="activeTab === tab\.id \? 'true' : 'false'"/, '页签暴露单选语义');
  assert.match(tpl, /:aria-controls="`usage-page-panel-\$\{tab\.id\}`"/, '页签指向对应 tabpanel');
  assert.match(tpl, /:tabindex="activeTab === tab\.id \? 0 : -1"/, 'roving tabindex');
  assert.match(tpl, /@click="selectTab\(tab\.id\)"/, '点击页签切到对应正文');
  assert.match(script, /activeTab\.value = id/, '切换动作只改活动页签，不重建正文');
  assert.match(tpl, /@keydown="onTabKeydown\(\$event, index\)"/, '页签要处理方向键 / Home / End');
  assert.match(
    script,
    /tabKeyTarget\(event\.key, index, PAGE_TABS\.length\)/,
    '键盘处理走可单测的键位映射（与外部来源页签同一份）',
  );
  // 四个 tabpanel 都要有稳定 id、由对应页签命名，并且各挂一次。
  for (const id of ['subscription', 'workbench', 'external', 'accounts']) {
    assert.match(tpl, new RegExp(`id="usage-page-panel-${id}"`));
    assert.match(tpl, new RegExp(`aria-labelledby="usage-page-tab-${id}"`));
  }
  assert.equal((tpl.match(/role="tabpanel"/g) || []).length, 4, '四个页面级页签各一个 tabpanel');
});

test('页面级页签条复用全局 .page-tabs 原语，不与 Hook 页各写一份', () => {
  const panel = read('usage/UsageAnalysisPanel.vue');
  const hooks = read('hooks/HooksPanel.vue');
  assert.match(templateOf(panel), /class="page-tabs"/, '用量分析页签条要挂共享类');
  assert.match(templateOf(hooks), /class="page-tabs"/, 'Hook 页签条也要挂共享类');
  // 容器分隔线、间距与 hover 底色只有 theme.css 一份。
  const theme = read('theme.css');
  const base = theme.match(/^\.page-tabs \{([^}]*)\}/m);
  assert.ok(base, 'theme.css 缺少 .page-tabs 基线规则');
  assert.match(base[1], /display:\s*flex/);
  assert.match(base[1], /gap:\s*2px/);
  assert.match(base[1], /border-bottom:\s*1px solid var\(--border\)/);
  assert.match(theme, /^\.page-tabs \.plugin-tab:not\(\.is-active\):hover \{/m, '共享 hover 规则必须存在');
  // 组件里不许再各自保留一份容器规则（那正是复审指出的重复与体积来源）。
  assert.doesNotMatch(
    panel.slice(panel.indexOf('<style scoped>')),
    /\.page-tabs/,
    '用量分析页不应再抄一份页签条样式'
  );
  assert.doesNotMatch(
    hooks.slice(hooks.indexOf('<style scoped>')),
    /\.hook-tabs/,
    'Hook 页签条样式应已移到共享原语'
  );
});

test('内容分离：四个页签各自独立，互不串内容', () => {
  const tpl = templateOf(read('usage/UsageAnalysisPanel.vue'));
  const subscription = pagePanel(tpl, 'subscription');
  const workbench = pagePanel(tpl, 'workbench');
  const external = pagePanel(tpl, 'external');
  const accounts = pagePanel(tpl, 'accounts');
  assert.match(subscription, /<SubscriptionUsageCard\s*\/>/, '套餐卡属于「套餐额度」');
  assert.doesNotMatch(subscription, /part="workbench"|part="external"|AccountsPanel/, '「套餐额度」页不许出现其他正文');
  assert.match(workbench, /<UsageWindow inline part="workbench"/, '工作台正文属于「工作台用量」');
  assert.doesNotMatch(workbench, /SubscriptionUsageCard|part="external"|AccountsPanel/, '「工作台用量」页不许出现套餐卡或其他正文');
  assert.doesNotMatch(external, /SubscriptionUsageCard|part="workbench"|AccountsPanel/, '「三方工具」页不许出现套餐卡与工作台正文');
  assert.match(external, /<UsageWindow inline part="external"/, '「三方工具」页只渲染外部工具正文');
  assert.match(accounts, /<AccountsPanel\s*\/>/, '账号管理属于「AI 账号」');
  assert.doesNotMatch(accounts, /SubscriptionUsageCard|part="workbench"|part="external"/, '「AI 账号」页不许出现其他正文');

  // 来源覆盖位于页面公共页头右侧（不在任何 tabpanel 内部），各页签共享可见。
  assert.equal((tpl.match(/<ExternalCoverage\b/g) || []).length, 1, '页面只渲染一枚公共来源覆盖 chip');
  assert.doesNotMatch(subscription, /<ExternalCoverage\b/, '套餐额度页签正文不应重复渲染来源覆盖');
  assert.doesNotMatch(workbench, /<ExternalCoverage\b/, '工作台页签正文不应重复渲染来源覆盖');
  assert.doesNotMatch(external, /<ExternalCoverage\b/, '三方工具页签正文不应再渲染来源覆盖');
  assert.doesNotMatch(accounts, /<ExternalCoverage\b/, 'AI 账号页签正文不应重复渲染来源覆盖');

  // UsageWindow 内部按 part 隐藏不属于当前页签的整块：工作台统计与外部工具段
  // 各有自己的闸门，页签切换不会靠叠 CSS 隐藏（那会把数据也留在 DOM 里）。
  const winSrc = read('usage/UsageWindow.vue');
  const winTpl = templateOf(winSrc);
  const winScript = winSrc.slice(winSrc.indexOf('<script setup>'), winSrc.indexOf('</script>'));
  assert.match(winScript, /const showWorkbench = computed\(\(\) => props\.part !== 'external'\)/);
  assert.match(winScript, /const showExternal = computed\(\(\) => props\.part !== 'workbench'\)/);
  assert.match(winTpl, /<UsageSourceStats\s+v-if="showWorkbench"/, '工作台统计只在工作台页签渲染');
  assert.match(winTpl, /<section v-if="showExternal" class="usage-external-section">/, '外部工具只在三方工具页签渲染');
});

test('状态保留：四个页签用 v-show 常挂载，时间范围与外部来源选择各留一份', () => {
  const panelSrc = read('usage/UsageAnalysisPanel.vue');
  const tpl = templateOf(panelSrc);
  // 关键：tabpanel 用 v-show（渲染后仅切换 display），不是 v-if——否则切走即
  // 卸载，回来时 rangeDays / activeSource 都回到默认值。四个页签在模板里同时
  // 存在，两个 UsageWindow 也同时挂载。
  assert.equal(
    (tpl.match(/v-show="activeTab === '(?:subscription|workbench|external|accounts)'"/g) || []).length,
    4,
    '四个页面级页签都必须用 v-show 保持挂载',
  );
  assert.doesNotMatch(tpl, /v-if="activeTab/, '页签正文不许用 v-if 卸载');
  assert.equal((tpl.match(/<UsageWindow\b/g) || []).length, 2, '两个正文实例都要在模板里');

  // 时间范围是 UsageWindow 实例自己的 ref：两个实例各一份，互不影响；页面不
  // 持有、也不通过 prop 共享它。
  const winSrc = read('usage/UsageWindow.vue');
  assert.match(winSrc, /const rangeDays = ref\(7\)/, '时间范围由每个正文实例自己持有');
  const panelScript = panelSrc.slice(panelSrc.indexOf('<script setup>'), panelSrc.indexOf('</script>'));
  assert.doesNotMatch(panelScript, /rangeDays|RANGE_OPTIONS|range-days/, '页面不许把时间范围提成共享状态');
  // 外部来源页签的活动态也由实例内的 useExternalSourceTabs 持有；页面不代管。
  assert.match(winSrc, /const externalTabs = useExternalSourceTabs\(\)/);
  assert.doesNotMatch(panelScript, /useExternalSourceTabs|EXTERNAL_SOURCE_TABS/, '页面不许代管外部来源选择');

  // 页面统一重扫一次，两个内嵌实例都关掉自动重扫；各自的刷新按钮仍是 force 重扫。
  assert.match(panelScript, /onMounted\(\(\) => \{\s*refreshUsage\(\);\s*\}\);/);
  assert.equal(
    (tpl.match(/:auto-refresh="false"/g) || []).length,
    2,
    '两个内嵌实例都由页面统一重扫，避免同一份数据扫两遍',
  );
  const winTpl = templateOf(winSrc);
  const winScript = winSrc.slice(winSrc.indexOf('<script setup>'), winSrc.indexOf('</script>'));
  assert.equal(
    (winTpl.match(/@click="onRefresh"/g) || []).length,
    3,
    '工作台、外部工具与无来源空态的刷新按钮都要走 onRefresh',
  );
  assert.match(
    winScript,
    /function onRefresh\(\) \{\s*autoReselectFor = null;\s*return withLoading\('usageRefresh', \(\) => refreshUsage\(null, true\)\);\s*\}/,
    '两处刷新按钮共用 force 重扫并重置自动重选守卫',
  );
});

// --- ③ 概览页只剩一块用量读数：今日模型用量卡 ------------------------------

test('概览页不再有套餐用量卡与「模型用量」入口，今日用量搬到独立卡片并带 Top 3', () => {
  const overview = read('shell/OverviewPanel.vue');
  const tpl = templateOf(overview);
  assert.doesNotMatch(
    tpl,
    /usage-card|套餐用量|plan-grid|SubscriptionUsageCard|UsageWindow/,
    '概览模板里还残留套餐用量卡的标记',
  );
  assert.doesNotMatch(tpl, /openUsageWindow|openSubscriptionWindow/, '概览模板里还有打开用量窗口的动作');
  // 内核卡只剩 Node.js / 数据目录两格；「今日用量」已搬到独立卡片。
  const metricsStart = tpl.indexOf('<div class="metrics">');
  assert.ok(metricsStart > 0, '概览模板里应有两格指标');
  const metrics = tpl.slice(metricsStart, tpl.indexOf('<el-alert', metricsStart));
  assert.equal((metrics.match(/class="metric"/g) || []).length, 2, '内核卡应只剩两格指标');
  assert.match(metrics, /<span>Node\.js<\/span>/);
  assert.match(metrics, /<span>数据目录<\/span>/);
  assert.doesNotMatch(metrics, /今日用量/, '今日用量必须搬出内核卡');
  // 新卡：整宽、带今日总量与 Top 3 列表；数据走 todayRows（后端 today_models）。
  const cardAt = tpl.indexOf('class="card usage-today-card"');
  assert.ok(cardAt > 0, '概览模板里应有「今日模型用量」卡');
  const card = tpl.slice(cardAt, tpl.indexOf('</div>\n\n      <!-- 2026-10-07', cardAt));
  assert.match(card, /今日模型用量/);
  assert.match(card, /usage-today-value/);
  assert.match(card, /todayRows/);
  assert.match(card, /usage-model-bar/);
  // 脚本侧也不能还引着两扇窗口 / 迁走的卡片（注释已剥，命中即真实引用）。
  const script = commentless(overview.slice(0, overview.indexOf('<template>')));
  assert.doesNotMatch(
    script,
    /openUsageWindow|openSubscriptionWindow|UsageWindow|SubscriptionUsageCard/,
    '概览脚本里还留着用量窗口 / 套餐卡的引用',
  );
  // 旧位置的样式必须删干净：迁移之后它们不再有任何作用方，留着只会让人以为
  // 概览还在画套餐分块（ui/AGENTS.md「旧位置的规则必须删干净」）。
  const style = commentless(overview.slice(overview.indexOf('<style scoped>')));
  for (const selector of ['.plan-', '.usage-card', '.plan-head-actions', '.usage-consent-tip']) {
    assert.ok(!style.includes(selector), `概览 scoped 仍残留 ${selector} 规则`);
  }
});

test('今日模型用量 Top 3 用带 1/2/3 数字的金 / 银 / 铜奖杯表示名次', () => {
  const overview = read('shell/OverviewPanel.vue');
  const tpl = templateOf(overview);
  const cardAt = tpl.indexOf('class="card usage-today-card"');
  assert.ok(cardAt > 0, '概览模板里应有「今日模型用量」卡');
  const card = tpl.slice(cardAt, tpl.indexOf('</div>\n\n      <!-- 2026-10-07', cardAt));
  const rankAt = card.indexOf('class="usage-rank"');
  assert.ok(rankAt >= 0, 'Top 3 每行应有名次图标槽');
  const rankEnd = card.indexOf('>', rankAt);
  const rankTag = card.slice(rankAt, rankEnd + 1);
  // 名次仍由读屏标签说清楚（冠军 / 亚军 / 季军），图形本身对读屏隐藏。
  assert.match(rankTag, /role="img"/);
  assert.match(rankTag, /:aria-label="TOP_RANKS\[index\]\.label"/);
  assert.match(rankTag, /:style="\{ color: TOP_RANKS\[index\]\.color \}"/);
  assert.match(card, /<el-icon :size="22" aria-hidden="true"><Trophy \/><\/el-icon>/);
  assert.match(card, /class="usage-rank__num"[^>]*>\{\{ index \+ 1 \}\}</, '奖杯上应显示 1 / 2 / 3 名次数字');
  // 行样式里旧的圆形底 / 字体徽标已删干净，新图标不会再次被套圆底。
  const style = commentless(overview.slice(overview.indexOf('<style scoped>')));
  assert.doesNotMatch(style, /usage-top-row:first-child \.usage-rank/);
  const themeStyle = commentless(read('theme.css'));
  assert.match(themeStyle, /\.usage-rank__num\s*\{[^}]*font-variant-numeric:\s*tabular-nums;/);
  assert.match(themeStyle, /\.usage-rank__num\s*\{[^}]*pointer-events:\s*none;/);
  const rules = allRulesIncludingVue();
  assert.equal(effectiveDeclaration(['usage-rank'], rules, 'display'), 'inline-flex');
  assert.equal(effectiveDeclaration(['usage-rank'], rules, 'background'), null);
  assert.equal(effectiveDeclaration(['usage-rank'], rules, 'border-radius'), null);
  // 三档颜色必须走语义 token，且两套主题各有定义；定义集中在 usage.js 供两处列表共用。
  const script = commentless(read('usage/usage.js'));
  const theme = read('theme.css');
  const root = theme.match(/:root\s*\{([\s\S]*?)\n\}/m);
  const dark = theme.match(/html\.dark\s*\{([\s\S]*?)\n\}/m);
  assert.ok(root && dark, 'theme.css 应有 :root 与 html.dark 两套 token');
  for (const token of ['--medal-gold', '--medal-silver', '--medal-bronze']) {
    assert.ok(script.includes(`color: 'var(${token})'`), `脚本应引用语义 token ${token}`);
    assert.ok(root[1].includes(`${token}: #`), `:root 缺 ${token}`);
    assert.ok(dark[1].includes(`${token}: #`), `html.dark 缺 ${token}`);
  }
});

test('套餐卡整体迁入 SubscriptionUsageCard.vue：「查看详情」已删，刷新与凭据入口保留', () => {
  const card = read('subscription/SubscriptionUsageCard.vue');
  const code = commentless(card);
  assert.match(code, /class="card usage-card"/, '套餐卡应是一张有卡头的 card');
  assert.match(code, /class="plan-table"/, '整宽服务商横表仍在');
  assert.match(code, /class="plan-tier-value"/, '额度行仍在条外渲染百分比');
  // 入口隐藏的是「查看详情」：模板与脚本都不许再出现它或其动作。
  assert.doesNotMatch(code, /查看详情/, '「查看详情」按钮应已删除');
  assert.doesNotMatch(code, /openSubscriptionWindow/, '卡片不该再打开套餐用量独立窗口');
  // 但卡片自身的两个既有能力保留：刷新（数据仍要能更新）与前往模型设置。
  assert.match(code, /@click="onRefreshPlan"/, '刷新按钮必须保留');
  assert.match(code, /@click="openHarnessWindow"/, '「前往模型设置」入口必须保留');
  // 抬头文案统一为「套餐额度」，与调用页的「用量分析」页头不是同一个名字。
  assert.match(code, /套餐额度/);
  assert.doesNotMatch(templateOf(card), /套餐用量/, '套餐卡可见文案应统一为「套餐额度」');
});

// 首次进入会连着打几个云端接口（DeepSeek / MiniMax / opencode / 2api…），
// 之前的卡片在数据回来前把「还没回答」画成「未配置凭据」，看起来像卡住。
test('套餐卡首次加载先给骨架，数据回来再淡入内容', () => {
  const card = commentless(read('subscription/SubscriptionUsageCard.vue'));
  assert.match(
    card,
    /v-if="subscription\.initialLoading && !subscription\.data"/,
    '没有数据且请求在途时必须走骨架分支'
  );
  assert.match(card, /class="plan-table plan-skeleton"/, '骨架沿用整宽横表的形状');
  assert.match(card, /<Transition name="plan-swap" mode="out-in">/, '骨架与内容之间要有切换过渡');
  assert.match(card, /plan-swap-enter-active/, '过渡样式必须存在');
  // 骨架期间刷新按钮应显示 loading，而不是先闪一下「前往模型设置」。
  assert.match(card, /subscription\.loading \|\| subscription\.initialLoading/, '在途时刷新按钮要转圈');
});

// --- ④ 入口隐藏 ≠ 能力删除 ---------------------------------------------------

test('两扇独立窗口仍挂在 main.js，Rust 命令与 capability 一个不少', () => {
  const main = read('main.js');
  assert.match(main, /import UsageWindow from '\.\/usage\/UsageWindow\.vue';/);
  assert.match(main, /import SubscriptionWindow from '\.\/subscription\/SubscriptionWindow\.vue';/);
  assert.match(main, /params\.has\('usage'\)/);
  assert.match(main, /params\.has\('subscription'\)/);
  assert.match(main, /isUsageViewer\s*\?\s*UsageWindow/);
  assert.match(main, /isSubscriptionViewer\s*\?\s*SubscriptionWindow/);

  // Rust 侧命令仍注册：本轮删的是界面入口，不是窗口能力。
  const lib = readRoot('src-tauri/src/lib.rs');
  assert.match(lib, /usage::local::open_usage_window/);
  assert.match(lib, /usage::subscription::open_subscription_window/);

  // 独立窗口继续拥有各自的业务命令权限。
  for (const [rel, perm] of [
    ['usage-viewer.json', 'allow-usage-viewer'],
    ['subscription-viewer.json', 'allow-subscription-viewer'],
  ]) {
    const cap = JSON.parse(readRoot(`src-tauri/capabilities/${rel}`));
    assert.equal(cap.windows.length, 1, `${rel} 应仍只绑一扇窗口`);
    assert.ok(cap.permissions.includes(perm), `${rel} 缺 ${perm}`);
  }

  // app-commands.json 的命令白名单是窗口能力的另一半：视图与刷新命令仍在。
  const perms = JSON.parse(readRoot('src-tauri/permissions/app-commands.json'));
  const byId = new Map(perms.permission.map((entry) => [entry.identifier, entry]));
  for (const [id, commands] of [
    ['allow-usage-viewer', ['get_model_usage', 'set_usage_external_sources']],
    [
      'allow-subscription-viewer',
      ['get_subscription_usage', 'set_codex_usage_enabled', 'open_usage_window', 'open_harness', 'builtin_status'],
    ],
  ]) {
    const entry = byId.get(id);
    assert.ok(entry, `app-commands.json 缺 ${id}`);
    for (const command of commands) {
      assert.ok(entry.commands.allow.includes(command), `${id} 不再允许 ${command}`);
    }
  }
});

// --- ⑤ ViewerShell / UsageWindow 的 inline 形态 ------------------------------

test('ViewerShell 区分独立窗和内嵌内容区布局', () => {
  const shell = read('shell/ViewerShell.vue');
  assert.match(shell, /inline:\s*\{\s*type:\s*Boolean,\s*default:\s*false\s*\}/, 'inline 必须默认 false');
  // 模板把 inline 落到根类上（`:class` 数组）——只加 prop 不挂类，样式覆盖永不生效。
  assert.match(shell, /:class="\[shellClass, \{ 'viewer-shell--inline': inline \}\]"/);

  const rules = allRulesIncludingVue();
  // 窗口模式（默认）：占满视口 / 窗口底色 / 裁切。
  assert.equal(effectiveDeclaration(['viewer-shell'], rules, 'height'), '100vh');
  assert.equal(effectiveDeclaration(['viewer-shell'], rules, 'background-color'), 'var(--window)');
  assert.equal(effectiveDeclaration(['viewer-shell'], rules, 'overflow'), 'hidden');
  // 内嵌模式：跟随面板布局——否则面板里会出现一扇固定 100vh 的「窗口」。
  assert.equal(effectiveDeclaration(['viewer-shell--inline'], rules, 'height'), 'auto');
  assert.equal(effectiveDeclaration(['viewer-shell--inline'], rules, 'background-color'), 'transparent');
  assert.equal(effectiveDeclaration(['viewer-shell--inline'], rules, 'overflow'), 'visible');
});

test('UsageWindow inline：脉冲归主壳，窗口模式的高度与滚动契约不变', () => {
  const usageWindow = read('usage/UsageWindow.vue');
  assert.match(usageWindow, /inline:\s*\{\s*type:\s*Boolean,\s*default:\s*false\s*\}/);
  // 脉冲类 `pulse-active` 只能有一个订阅方：内嵌时归主壳 App.vue，本组件不 toggle。
  assert.match(
    usageWindow,
    /if \(!props\.inline\) \{\s*watchEffect\(\(\) => \{\s*document\.body\.classList\.toggle\('pulse-active', ioActive\.value\);/,
    '内嵌时不许再订阅鲸眼脉冲（两个订阅方谁先卸载谁留下脏类）',
  );
  const shellTag = openTagAt(usageWindow, 'ViewerShell');
  assert.match(shellTag.tag, /shell-class="usagewin"/);
  assert.match(shellTag.tag, /:inline="inline"/, 'inline 必须真的转交给共享外壳');

  // 祖先条件选择器（`.usagewin.viewer-shell--inline …`）层叠工具看不见，按
  // ui/AGENTS.md §判据2 改读剥注释后的规则原文；窗口模式的基线规则同样读原文，
  // 避免 inline 覆盖被工具当成窗口模式的答案。
  const scopedStyle = /<style scoped>([\s\S]*?)<\/style>/.exec(usageWindow);
  assert.ok(scopedStyle, 'UsageWindow 应有 scoped 样式块');
  const style = stripComments(scopedStyle[1]);
  const rules = ruleBlocks(style);
  const ruleOf = (selector) => rules.find((rule) => rule.selector === selector);
  const baseWin = ruleOf('.usagewin');
  assert.ok(baseWin, '缺少 .usagewin 基线规则');
  assert.match(baseWin.body, /height:\s*100vh/, '窗口模式仍是定高窗口');
  assert.match(baseWin.body, /background:\s*var\(--window\)/, '窗口模式仍有窗口底色');
  const baseMain = ruleOf('.usagewin-main');
  assert.ok(baseMain, '缺少 .usagewin-main 基线规则');
  assert.match(baseMain.body, /overflow-y:\s*auto/, '窗口模式下 main 必须能滚（外部来源那段靠它）');
  const inlineWin = ruleOf('.usagewin.viewer-shell--inline');
  assert.ok(inlineWin, '缺少内嵌模式的 .usagewin 覆盖规则');
  assert.match(inlineWin.body, /height:\s*auto/, '内嵌模式不许占 100vh');
  assert.match(inlineWin.body, /background:\s*transparent/, '内嵌模式不许再画窗口底色');
  const inlineMain = ruleOf('.usagewin.viewer-shell--inline .usagewin-main');
  assert.ok(inlineMain, '缺少内嵌模式的 main 覆盖规则');
  assert.match(inlineMain.body, /flex:\s*none/, '内嵌时 main 不许被压扁');
  assert.match(inlineMain.body, /overflow:\s*visible/, '内嵌时滚动交给面板 main，main 不许自己滚');
  assert.match(inlineMain.body, /scrollbar-gutter:\s*auto/, '内嵌时不再预留窗口滚动条槽');
});

test('模型用量卡头用语义图标（柱状图），不再拿品牌鲸鱼当区块图标', () => {
  const usageWindow = read('usage/UsageWindow.vue');
  const tpl = templateOf(usageWindow);
  const headAt = tpl.indexOf('<header class="usagewin-head">');
  assert.ok(headAt >= 0, '找不到模型用量卡头');
  const headEnd = tpl.indexOf('</header>', headAt);
  assert.ok(headEnd > headAt, '卡头没有收尾');
  const head = tpl.slice(headAt, headEnd);
  // 2026-10-28 用户截图指认「不应该是小黑鱼」：`/whale-icon.png` 是应用品牌标，
  // 放进区块标题既不表意（这块讲的是 token 用量），深色卡面上还几乎看不见。
  assert.doesNotMatch(head, /whale-icon/, '模型用量卡头不许再用品牌鲸鱼图标');
  // 形状与「套餐用量」卡头对齐：accent 方块 + 白色图形（全局 `.card-title-icon`）。
  assert.match(
    head,
    /<span class="card-title-icon" aria-hidden="true"><el-icon><Histogram \/><\/el-icon><\/span>/,
    '区块图标应为 .card-title-icon 方块 + Histogram（用量 = 柱状图，14px 下仍读得出）',
  );
  // 图标必须真的按名导入：漏 import 时模板把它求值成 undefined，图标静默消失。
  assert.match(
    usageWindow,
    /import \{[^}]*\bHistogram\b[^}]*\} from '@element-plus\/icons-vue'/,
    'Histogram 必须从 @element-plus/icons-vue 导入',
  );
});

test('套餐卡并入独立窗口的两处信息：查询实例 tooltip 与「尚未查询」年龄胶囊', () => {
  // 2026-10-28 用户问「这两个入口是什么」后核对：原套餐用量窗口比卡多出的
  // 有效信息只有「这份余额属于哪个实例/profile」与「从未查询成功」这两种；
  // 其余是窗口 chrome / 纵向布局。把这两处并进卡里，入口就不必恢复。
  const card = read('subscription/SubscriptionUsageCard.vue');
  assert.match(
    card,
    /const instanceLabel = computed\(\(\) => \{[\s\S]{0,220}?subscription\.data\.instance[\s\S]{0,200}?profile \$\{info\.profile\}/,
    '卡必须从 subscription.data.instance 拼出实例 / profile 标识',
  );
  assert.match(
    card,
    /const cardInfoTip = computed\([\s\S]{0,260}?当前查询环境：\$\{instanceLabel\.value\}/,
    '卡头 ⓘ tooltip 文案必须在存在实例信息时带出当前查询环境',
  );
  assert.match(
    templateOf(card),
    /:content="cardInfoTip"[\s\S]{0,160}:aria-label="cardInfoTip"/,
    '卡头 ⓘ 的 tooltip 与 aria-label 必须共用 cardInfoTip',
  );
  assert.match(card, /\{\{ row\.queriedCompact \|\| '尚未查询' \}\}/, '从未查询成功时要写「尚未查询」，不能空白');
  assert.match(card, /function agePillTitle\(row\)/, '年龄胶囊的悬停说明要走同一个判据');
  assert.match(card, /尚未获取到数据，点击重试/, '悬停说明要覆盖从未查询成功的情形');
});

test('用量分析页 tooltip 图标与核心术语全页一致，解释性长文案已收敛到 ⓘ', () => {
  const files = [
    'usage/UsageAnalysisPanel.vue',
    'usage/UsageWindow.vue',
    'usage/UsageSourceStats.vue',
    'usage/ExternalCoverage.vue',
    'subscription/SubscriptionUsageCard.vue',
  ];
  for (const rel of files) {
    const tpl = templateOf(read(rel));
    const tooltips = [...tpl.matchAll(/<el-tooltip\b[^>]*>[\s\S]*?<\/el-tooltip>/g)];
    assert.ok(tooltips.length >= 1, `${rel} 应包含统一规范的 ⓘ tooltip`);
    for (const [block] of tooltips) {
      assert.match(block, /placement="bottom-start"/, `${rel} 的 tooltip 方向须统一为 bottom-start`);
      assert.match(block, /:show-after="80"/, `${rel} 的 tooltip show-after 须统一为 80`);
      if (block.includes('class="usage-updated"')) {
        // 页头更新时间是文本触发，不是 ⓘ；但仍须与 ⓘ 共用同一套定位与完整 aria-label。
        assert.match(
          block,
          /:content="updatedTitle"[\s\S]*?class="usage-updated"[\s\S]*?:aria-label="updatedTitle"/,
          `${rel} 的更新时间 tooltip 须与文本共用 updatedTitle`,
        );
        continue;
      }
      assert.match(
        block,
        /<el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="[^"]+"><InfoFilled \/><\/el-icon>/,
        `${rel} 的 ⓘ 图标须统一使用 .head-tip-icon、tabindex="0"、role="note" 与 :aria-label`,
      );
    }
  }
  // 套餐卡登录说明收进开关旁的 ⓘ，开关本体与错误/空态仍常驻可见。
  const cardTpl = templateOf(read('subscription/SubscriptionUsageCard.vue'));
  assert.doesNotMatch(cardTpl, /usage-consent-tip/, '套餐卡登录说明应已收进 ⓘ，不再占整行段落');
  assert.match(cardTpl, /<CodexUsageConsent inline \/>[\s\S]{0,220}:content="CODEX_USAGE_CONSENT_TIP"/);
  // 工作台模型用量列表：Top 3 奖杯（带 1/2/3 数字），第 4 名起显示普通序号，不再用彩色方块。
  const stats = read('usage/UsageSourceStats.vue');
  const statsTpl = templateOf(stats);
  const listAt = statsTpl.indexOf('class="usage-model-list"');
  assert.ok(listAt > 0, '找不到模型用量列表');
  const modelListTpl = statsTpl.slice(listAt, statsTpl.indexOf('</section>', listAt));
  assert.doesNotMatch(modelListTpl, /usage-model-chip/, '模型列表不再用彩色方块当图例');
  assert.match(modelListTpl, /v-if="index < 3"/);
  assert.match(modelListTpl, /class="usage-rank"/);
  assert.match(modelListTpl, /:aria-label="TOP_RANKS\[index\]\.label"/);
  assert.match(modelListTpl, /:style="\{ color: TOP_RANKS\[index\]\.color \}"/);
  assert.match(modelListTpl, /<el-icon :size="22" aria-hidden="true"><Trophy \/><\/el-icon>/);
  assert.match(modelListTpl, /class="usage-rank__num"[^>]*>\{\{ index \+ 1 \}\}</, '奖杯上应显示 1 / 2 / 3');
  assert.match(modelListTpl, /class="usage-model-rank"[^>]*>\{\{ index \+ 1 \}\}</, '第 4 名起显示普通序号');
  const statsScript = commentless(stats.slice(0, stats.indexOf('<template>')));
  assert.match(statsScript, /TOP_RANKS/);
  assert.match(statsScript, /Trophy/);
  const statsStyle = commentless(stats.slice(stats.indexOf('<style scoped>')));
  assert.doesNotMatch(statsStyle, /\.usage-model-chip\b/);
  assert.match(statsStyle, /\.usage-model-rank\s*\{[^}]*font-variant-numeric:\s*tabular-nums;/);
  assert.match(cardTpl, /<el-alert\b/, '套餐卡错误横幅必须保持常驻可见');
  // 统计组件：按天趋势说明收进 ⓘ，单位与标签统一为 tokens / 请求次数。
  assert.match(statsTpl, /<h3>按天用量趋势<\/h3>/);
  assert.doesNotMatch(statsTpl, /按天 Token 趋势|Tokens 用量|按模型堆叠；悬停查看当日各模型明细/);
  assert.match(statsTpl, /class="usage-donut-label">tokens<\/text>/);
  assert.match(statsTpl, /class="usage-heat-tip-label">请求次数<\/span>/);
  assert.match(statsTpl, /:content="TREND_TIP"/);
  // 来源覆盖：大段说明收进 ⓘ，保留「仅精确来源计入合计」，不再渲染缺口行。
  const covTpl = templateOf(read('usage/ExternalCoverage.vue'));
  assert.doesNotMatch(covTpl, /usage-coverage-hint|合计只覆盖「精确」来源/);
  assert.match(covTpl, /:content="COVERAGE_TIP"/);
  assert.match(covTpl, /仅精确来源计入合计/);
  assert.doesNotMatch(covTpl, /缺口：|usage-coverage-missing/);
});

// --- 反向验：断言真的能命中它要拦的回归 --------------------------------------

test('判据自检：结构断言对「把卡搬回概览 / 栅格回两行」真的转红', () => {
  // 反向验的变异必须在**被测产物**上剪贴，而不是另写一段相似的假代码：
  // 变异后先断言「新串读得到被搬回的东西」，再确认同一条判据会抛错。
  const tpl = templateOf(read('shell/OverviewPanel.vue'));
  const movedBack = tpl.replace(
    '<div class="metrics">',
    '<div class="card usage-card"><h2>套餐用量</h2></div>\n          <div class="metrics">',
  );
  assert.notEqual(movedBack, tpl, '反向验变异没有命中概览模板（原串没被改到）');
  assert.match(movedBack, /usage-card[\s\S]*套餐用量/, '变异后的模板必须真的包含被搬回的套餐卡');
  assert.throws(
    () => assert.doesNotMatch(movedBack, /usage-card|套餐用量/),
    '「概览不再有套餐卡」断言没有命中搬回的卡——这条判据是瞎的',
  );

  // 概览行模板：在**产物**上把三行改回两行，确认判据会红（旧写法只是在本
  // 文件里拼两个字符串自证，不碰被测文件——2026-10-28 评审指出的假反向验）。
  const overview = read('shell/OverviewPanel.vue');
  const threeRows = 'grid-template-rows: auto auto minmax(min-content, 1fr)';
  assert.ok(overview.includes(threeRows), '概览行模板不是当前的三行值，先核对设计');
  const twoRows = overview.replace(
    threeRows,
    'grid-template-rows: auto minmax(min-content, 1fr)',
  );
  assert.notEqual(twoRows, overview, '反向验变异没有命中概览行模板');
  assert.throws(
    () => assert.match(twoRows, /grid-template-rows:\s*auto auto minmax\(min-content, 1fr\)/),
    '概览行模板断言没有命中两行值',
  );

  // 反向验：把套餐卡塞回「工作台用量」页签正文里，分离断言必须转红。
  const usageTpl = templateOf(read('usage/UsageAnalysisPanel.vue'));
  const mergedBack = usageTpl.replace(
    '<div class="card usage-model-card">',
    '<SubscriptionUsageCard />\n      <div class="card usage-model-card">',
  );
  assert.notEqual(mergedBack, usageTpl, '反向验变异没有命中 UsageAnalysisPanel 模板');
  assert.throws(
    () => assert.doesNotMatch(pagePanel(mergedBack, 'workbench'), /<SubscriptionUsageCard\b/),
    '「工作台用量页签不含套餐卡」断言没有命中被塞回的套餐卡',
  );
});
