// 概览页与侧栏的**设计稿对齐**契约（2026-10-07 用户反馈「脱离设计稿太多了」后
// 逐块比对写下的一组判据）。
//
// 判据一律走**层叠后的生效值**（`effectiveDeclaration`），不比原始 CSS 子串：
// 出事那次的形态正是「每处单看都合理、叠起来才不对」——指标格被 theme.css
// 的全局 `.metric`（描边 + 底色 + 10/12 内边距）盖成三个独立卡片，而 scoped
// 只写了 `min-width: 0`，任何「我看看 scoped 里写了什么」的检查都看不出冲突。
//
// 另一类判据是**模板结构**（用 / 网格用哪个元素承载落位）。这类不看 CSS：
// `grid-column: 1/-1` 写在 `.callout-firstrun` 上还是没写，是模板与栅格的组合事实。
import assert from 'node:assert/strict';
import test from 'node:test';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const { parse } = require(require.resolve('@vue/compiler-sfc', { paths: [require.resolve('vue')] }));
import {
  SRC,
  allRulesIncludingVue,
  cssFiles,
  effectiveDeclaration,
  ruleBlocks,
  stripComments,
  subjectTokens,
} from './lib/css-cascade.mjs';

/** `ui/src` 下所有 `.vue` 与 `.js`，递归。**必须带 `.js`**：独立窗口的挂载
 *  点在 `main.js`（它按窗口类型挑根组件），只扫 `.vue` 会把「已经挂在窗口上了」
 *  误判成「没有任何地方挂载」。 */
function srcScriptFiles(dir = SRC, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const p = resolve(dir, entry.name);
    if (entry.isDirectory()) srcScriptFiles(p, out);
    else if (p.endsWith('.vue') || p.endsWith('.js')) out.push(p);
  }
  return out;
}

// 必须带 `.vue` 的 scoped 块：面板级样式大半写在组件里，只扫 `.css` 时
// `.kernel-summary` / `.sidebar__theme-btn` 这些规则一条都查不到，判据会退化成
// 「只查全局基线」——那不是层叠，只是 theme.css。
const RULES = allRulesIncludingVue();
const overview = readFileSync('ui/src/shell/OverviewPanel.vue', 'utf8');
const sidebar = readFileSync('ui/src/shell/SideBar.vue', 'utf8');
const controlTower = readFileSync('ui/src/diagnostics/ControlTower.vue', 'utf8');
const diagnosticsCss = readFileSync('ui/src/diagnostics/diagnostics.css', 'utf8');
const themeCss = readFileSync('ui/src/theme.css', 'utf8');
const versionsPanel = readFileSync('ui/src/kernel/VersionsPanel.vue', 'utf8');
// 2026-10-28：原概览页的「套餐用量」卡整体迁到「用量分析」页的上半屏
// （`ui/src/subscription/SubscriptionUsageCard.vue`）。套餐卡的模板与样式断言
// 因此改读这份文件——概览模板里一个字都不该再提它。
const subscriptionCard = readFileSync('ui/src/subscription/SubscriptionUsageCard.vue', 'utf8');

/** scoped 样式块的内容（`.vue` 里最后一个 `<style scoped>`）。 */
function scopedStyle(src) {
  const start = src.indexOf('<style scoped>');
  assert.ok(start > 0, '找不到 <style scoped> 块');
  return src.slice(start);
}

/**
 * `.vue` 的模板块，HTML 注释已剥。
 *
 * 为什么判据要专门挑模板块：本仓每个模板都带着大段解释「为什么这么写」的中文
 * 注释，而注释里经常**原样引用被判据的词**（「活动视图已同步」那条为什么不画、
 * 「插件中心那个 ⓘ」现在在哪）。按整份文件 indexOf / doesNotMatch，判据会把自己
 * 写的解释当成命中。同一个坑这轮已经踩了三次，三次都是扫全文。
 */
function templateOf(src) {
  const start = src.indexOf('<template>');
  assert.ok(start >= 0, '找不到 <template>');
  // 收尾边界取 `<style` 而不是 `<style scoped>`：PluginsPanel 没有自己的
  // scoped 块（样式都在 theme.css），写死 scoped 会在这类文件上直接 assert 挂掉。
  const styleAt = src.indexOf('<style', start);
  const end = styleAt > start ? styleAt : src.length;
  return src.slice(start, end).replace(/<!--[\s\S]*?-->/g, '');
}

// 卡头标题左侧那枚 accent 方块（`.card-title-icon`）在 2026-10-10 从概览页
// 铺到了全部六个面板，于是「`<h2>` 的全部文字就是这个标题」这类断言都得先
// 把它吃掉。写成两个共享构造器而不是把各处断言放宽成 `[\s\S]*?`——放宽之后
// 就再也钉不住「方块紧挨标题、标题后面没有别的东西」了，而后者正是这条设计
// 规则真正要说的。
const CARD_ICON_SPAN = '<span class="card-title-icon"[^>]*>[\\s\\S]*?</span>';
const cardTitle = (title) => new RegExp(`<h2[^>]*>\\s*(?:${CARD_ICON_SPAN}\\s*)*${title}\\s*<`);
const dividerTitle = (title) =>
  new RegExp(`<h3 class="section-divider">\\s*(?:${CARD_ICON_SPAN}\\s*)*${title}`);

// --- 概览主栅格落位 -------------------------------------------------------
//
// 设计稿 `.grid` 是 1.25fr / 0.75fr 两列，「需要关注」整宽、当前内核与系统
// 同行、最近操作整行。这四条落位用 `order` + `grid-column` 表达（`grid-row`
// 会在「需要关注」缺席时整体前移，`order` 对此免疫）。
//
// 2026-10-28：用户要求把套餐用量并进侧栏新的「用量分析」页，概览这张卡整体
// 迁出——它原来的 `order: 3; grid-column: 1 / -1` 落位随之删除（见下面两条）。

test('概览主栅格取设计稿的 1.25fr / 0.75fr，账页皮肤下行缝 0、列缝 24px', () => {
  assert.equal(effectiveDeclaration(['overview-grid'], RULES, 'grid-template-columns'), 'minmax(0, 1.25fr) minmax(280px, 0.75fr)');
  // Kami Bento 卡片网格间距：行 12px / 列 14px。
  assert.equal(effectiveDeclaration(['overview-grid'], RULES, 'gap'), '12px 14px');
});

test('首次运行引导占首行整宽；套餐用量卡已迁出概览、不残留任何栅格落位', () => {
  assert.equal(effectiveDeclaration(['callout-firstrun'], RULES, 'grid-column'), '1 / -1');
  // 2026-10-28 用户要求把套餐用量并进侧栏「用量分析」页：卡片整体迁出概览，
  // 它原来的 `order: 3; grid-column: 1 / -1` 落位必须一并删除——元素已经不在
  // 这张栅格里，留着是一条没有作用方的声明（格子不会因为它而多一行）。
  assert.equal(effectiveDeclaration(['usage-card'], RULES, 'order'), null);
  assert.equal(effectiveDeclaration(['usage-card'], RULES, 'grid-column'), null);
  // 模板层面同样不许再提这张卡：连注释都已剥掉，命中即真实元素/绑定。
  const tpl = templateOf(overview);
  assert.doesNotMatch(
    tpl,
    /usage-card|套餐用量|plan-grid|UsageWindow|SubscriptionUsageCard/,
    '概览模板里还残留套餐用量卡的标记',
  );
  assert.doesNotMatch(
    tpl,
    /openUsageWindow|openSubscriptionWindow/,
    '概览不该再有打开用量 / 套餐窗口的动作',
  );
  // 旧位置的样式也必须删干净：scoped 里留着 `.plan-*` 就是一条没有作用方的规则，
  // 下一个人会以为概览还在画套餐分块。
  const scoped = stripComments(scopedStyle(overview));
  for (const selector of ['.plan-', '.usage-card', '.plan-head-actions', '.usage-consent-tip']) {
    assert.ok(
      !scoped.includes(selector),
      `概览 scoped 仍残留 ${selector} 规则——套餐卡迁走后旧样式没有删干净`,
    );
  }
});

test('当前内核卡在第 1 列，用 order 而不是 grid-row 落位', () => {
  assert.equal(effectiveDeclaration(['kernel-card'], RULES, 'grid-column'), '1');
  // 「需要关注」缺席时行号会前移，grid-row 随之错位；order 只管视觉顺序。
  assert.equal(effectiveDeclaration(['kernel-card'], RULES, 'grid-row'), null);
});

test('今日模型用量卡整宽占第二行：order 3 + grid-column 1 / -1，且今日用量已移出内核卡', () => {
  // 2026-10-31 用户要求：概览中间插入「今日模型用量 Top 3」，并把「今日用量」
  // 从当前内核卡搬到这里。落位必须用 order（需要关注缺席时行号会前移）。
  assert.equal(effectiveDeclaration(['usage-today-card'], RULES, 'order'), '3');
  assert.equal(effectiveDeclaration(['usage-today-card'], RULES, 'grid-column'), '1 / -1');
  assert.equal(effectiveDeclaration(['usage-today-card'], RULES, 'grid-row'), null);
  const tpl = templateOf(overview);
  assert.match(tpl, /class="card usage-today-card"/);
  // 内核卡只剩 Node.js / 数据目录两格，「今日用量」不再属于它。
  const metricsFrom = tpl.indexOf('<div class="metrics">');
  assert.ok(metricsFrom > 0, '内核卡里应还有指标格');
  const metrics = tpl.slice(metricsFrom, tpl.indexOf('<el-alert', metricsFrom));
  assert.equal((metrics.match(/class="metric"/g) || []).length, 2, '内核卡应只剩两格指标');
  assert.doesNotMatch(metrics, /今日用量/, '今日用量必须搬出内核卡');
  // 新卡片走 todayRows（后端 today_models 的 Top 3），不是前端自己找最后一天。
  const cardFrom = tpl.indexOf('class="card usage-today-card"');
  const card = tpl.slice(cardFrom, tpl.indexOf('</div>\n\n      <!-- 2026-10-07', cardFrom));
  assert.match(card, /todayRows/);
  assert.match(card, /usage-today-value/);
});

// --- 当前内核卡 -----------------------------------------------------------
//
// 设计稿 `.kernel-summary` 把版本号与状态行放在**同一个竖向块**里
// （版本号一行、`kernel-status-row` 下一行）。横排时状态胶囊会随内核状态
// 换到不同位置，这一行的读法就不稳定了——所以判据直接查模板结构。
//
// 2026-10-08 次级入口那一排三枚按钮也接进这个块（用户：「操作按钮迁移到
// 版本号右侧，靠右显示」）。落位因此变成**两行网格**：版本号 + 按钮同占
// 第一行（按钮靠右），状态行 `grid-column: 1 / -1` 独占第二行。理由是实测
// 宽度——版本号 98px + 按钮 354px + 状态行 287px = 739px，而卡内可用宽只有
// 482px，三者平铺会把状态行挤到折成三四行。
//
// **下面那条判据因此改写过一次**：它原来断言 `kernel-version` 与
// `kernel-status-row` 是「紧邻的两个兄弟」，按钮插进中间后那条正则必然失配。
// 但那条正则真正要拦的是「两者并排」，不是「两者相邻」——把相邻当成意图，
// 就会在往块里加第三个元素时逼人改判据而不是改布局。所以这里改成查**栅格
// 落位**：状态行必须跨两列独占第二行，这才是「不并排」的结构事实。

test('版本号与状态行不并排：状态行跨两列独占第二行', () => {
  assert.match(overview, /<div class="kernel-summary">\s*<!--[\s\S]*?-->\s*<div class="kernel-summary-main">/);
  assert.match(overview, /class="kernel-summary-main">[\s\S]*?<div\s+class="kernel-version"/);
  assert.match(overview, /class="kernel-summary-main">[\s\S]*?<div class="kernel-status-row">/);
  // 「不并排」的结构事实：版本号在第一行第 1 列，状态行跨满两列落在第二行。
  // 只查模板里的类名顺序是查不出并排的——CSS 才是落位的事实来源。
  assert.equal(effectiveDeclaration(['kernel-summary-main'], RULES, 'display'), 'grid');
  assert.equal(
    effectiveDeclaration(['kernel-summary-main'], RULES, 'grid-template-columns'),
    'minmax(0, 1fr) auto',
    '第一列随版本号伸缩、第二列按按钮实宽，右列才是「靠右」的前提',
  );
  assert.equal(effectiveDeclaration(['kernel-status-row'], RULES, 'grid-column'), '1 / -1');
  assert.equal(effectiveDeclaration(['kernel-status-row'], RULES, 'grid-row'), '2');
  assert.equal(effectiveDeclaration(['kernel-version'], RULES, 'grid-row'), '1');
});

test('次级入口在版本号右侧靠右：网格第二列 + justify-self: end', () => {
  const tpl = templateOf(overview);
  // **必须在 `.kernel-summary-main` 里面**，不能停在指标格下方。判位置按
  // 模板里两个锚点的先后顺序判，不按「文件里出现过这句话」——后者在按钮被
  // 搬回去时照样绿。这条断言的反向验第一版就漏在这里：只查了区间内有按钮，
  // 没查**区间之后**没有按钮，于是「搬回去」这种改坏完全抓不到。
  const mainAt = tpl.indexOf('class="kernel-summary-main"');
  const metricsAt = tpl.indexOf('class="metrics"');
  assert.ok(mainAt > 0 && metricsAt > mainAt, '应能找到 kernel-summary-main 与 metrics');
  const block = tpl.slice(mainAt, metricsAt);
  const after = tpl.slice(metricsAt);
  assert.match(block, /class="btn-row btn-row-sub"/, '次级入口这一排应落在版本号块内');
  assert.doesNotMatch(after, /class="btn-row btn-row-sub"/, '次级入口不许退回指标格下方');
  // 作用域：工作台窗口按内核各一枚（DSH 的 harness / MiniMax 的 mcode-workbench），
  // 官网网页版窗口是壳级窗口——两个内核下都要能从概览把窗口唤回台前（2026-11-09
  // 用户要求 MiniMax 也有和 DSH 一样的这排快捷按钮）。
  assert.match(
    block,
    /v-if="workbenchRunning \|\| officialChatOpen"/,
    '工作台窗口按内核各一枚；官网网页版窗口两个内核共用',
  );
  // 每一枚一枚都不能少。按**整枚按钮**（从开标签到收标签）计数，而不是
  // `assert.match(块, 文案)`——后者判的是「有一个」而不是「每一枚都在」。
  // 工作台窗口两个内核各一枚（DSH / MiniMax），官网网页版窗口两内核共用一枚。
  // 计数取 `<el-button … >文案</el-button>` 的完整形状，删一枚就少一次。
  for (const [label, expected] of [
    ['进入工作台', 2],
    ['切到官网网页版', 1],
  ]) {
    const re = new RegExp(`<el-button[\\s\\S]*?>\\s*${label}\\s*</el-button>`, 'g');
    const n = (block.match(re) || []).length;
    assert.equal(n, expected, `「${label}」应有 ${expected} 枚（实测 ${n} 枚）`);
  }
  // MiniMax 那枚必须接 `openMcode`，不能只长成 DSH 那枚的形状。
  assert.match(
    block,
    /v-if="isMcode && mcodeView\?\.running"[\s\S]*?@click="openMcode"[\s\S]*?进入工作台/,
    'MiniMax 的「进入工作台」应打开它自己的工作台窗口',
  );
  // 靠右：网格项默认 `stretch`，不钉 `justify-self: end` 就会被拉满整列、
  // 贴着版本号而不是右边。`justify-self` 不带伪类也不带后代条件，可以走
  // effectiveDeclaration。
  assert.equal(effectiveDeclaration(['kernel-summary-main', 'btn-row-sub'], RULES, 'grid-column'), '2');
  assert.equal(effectiveDeclaration(['kernel-summary-main', 'btn-row-sub'], RULES, 'grid-row'), '1');
  assert.equal(effectiveDeclaration(['kernel-summary-main', 'btn-row-sub'], RULES, 'justify-self'), 'end');
  // 左侧那条「挂在上方读数下方」的竖线与缩进随这次搬家删除：它表达的是
  // 「从属于下方那块读数」，而这一排现在与版本号同行。留着会成为一条没有
  // 归属的孤线，还白占 16px 卡内宽度。
  assert.equal(effectiveDeclaration(['btn-row-sub'], RULES, 'border-left'), null);
  assert.equal(effectiveDeclaration(['btn-row-sub'], RULES, 'padding-left'), null);
});

test('概览页不显示「刷新工作台」，一键重建那条能力不许跟着删', () => {
  // **判据扫的是剥掉注释的源码，不是全文**：这一条本轮就被自己的注释顶回来过一次
  // ——上面那段「为什么留着」的说明里原样写了这个函数名，按 `includes` 扫全文的话，
  // 判据把维护者写的解释当成了调用点（与 `templateOf` 那条注释里记的「同一个坑踩了
  // 三次」同形状）。HTML 注释与 JS 注释都要剥：`.vue` 里两段都有，而 `</template>`
  // 还有 `</template>` 槽位那种更早的收尾（`src.indexOf('</template>')` 会先撞上
  // `<template #content>`），按位置切片根本切不准。
  const stripAllComments = (src) =>
    src
      .replace(/<!--[\s\S]*?-->/g, '')
      .replace(/\/\*[\s\S]*?\*\//g, '')
      .replace(/^[ \t]*\/\/.*$/gm, '');
  // 2026-10-15 用户要求隐藏那枚按钮：它是这一排里唯一的**动作**（换掉整个工作台
  // 窗口 = 换掉渲染进程），而这一排其余两枚都只把窗口带到台前。判它「不在了」要
  // 按**文案在模板里**，不是按「按钮少了几个」——上面那条已经数过枚数。
  assert.doesNotMatch(templateOf(overview), /刷新工作台/, '概览页模板里不该再有这枚按钮');
  assert.doesNotMatch(
    stripAllComments(overview),
    /RefreshRight/,
    '图标 import 也要跟着删，留着就是没有作用方的声明',
  );
  // 但**能力不许跟着删**。按 ui/AGENTS.md 记下的那条先例（`instance.js` 的
  // `setDefaultInstance`：界面删了、函数不许删），没有调用方的 API 不是「永远走不到
  // 的代码」。手动出路只是变成两步——关掉工作台窗口，再点「工作台窗口」重新打开，
  // 那条路走完整建窗路径，同样换掉渲染进程。Rust 侧的 `harness_force_reload` /
  // `reset_budget` 一并留着，等的是把它挪进事故面板，还是由维护者另行决定删掉。
  const storeJs = readFileSync('ui/src/store.js', 'utf8');
  assert.match(storeJs, /export function forceReloadHarnessWindow/, '这个动作不许当死代码清掉');
  assert.match(storeJs, /invoke\('harness_force_reload'\)/, '它仍要指向那条唯一能换掉渲染进程的命令');
  const callers = srcScriptFiles()
    .map((file) => [file, stripAllComments(readFileSync(file, 'utf8'))])
    // store.js 里那处是**定义**不是调用：先把定义那一行从文本里拿掉，剩下的任何
    // 一处出现都是真调用点。**`.js` 一并扫**——只扫 `.vue` 时实测在 `ui/src` 下放
    // 一个 `.js` 调用点，100 条断言照样全绿，而动作与 store 本来就住在 `.js` 里。
    .map(([file, src]) => [file, src.replace('export function forceReloadHarnessWindow', '')])
    .filter(([, src]) => src.includes('forceReloadHarnessWindow'))
    .map(([file]) => file);
  assert.deepEqual(callers, [], '概览页不该再调 forceReloadHarnessWindow');
});

test('弹窗底部的操作排统一靠右，面板内的 .btn-row 不跟着变', () => {
  // 2026-10-09 用户要求「这类弹窗的操作按钮统一到右侧」，指的是自绘弹窗 / 浮层
  // **底部**那一排：进度浮层的「关闭」、事故面板的「去处理」。Element 的
  // `#footer` 本来就右对齐（迁移向导 / 预检 / 快照恢复都走它），缺的是自绘那两处。
  assert.equal(effectiveDeclaration(['dialog-actions'], RULES, 'justify-content'), 'flex-end');
  // 逐个点名，且数的是「类」而不是可见文案：「关闭」在进度浮层、日志弹窗等多处
  // 重名，按文案一 `includes` 就是好几枚，判据会变成掷骰子。
  for (const rel of ['shell/ProgressOverlay.vue', 'incidents/IncidentModal.vue']) {
    const tpl = templateOf(readFileSync(resolve(SRC, rel), 'utf8'));
    assert.equal(
      (tpl.match(/\bbtn-row dialog-actions\b/g) || []).length,
      1,
      `${rel} 的底部操作排应当恰好挂一处 dialog-actions`,
    );
  }
  // 弹窗**内部**按对象分组的那排不参与统一：事故面板每个嫌疑插件块里的
  // 「隔离 / 移除」作用于具体那一条，跟着对象走才对，右对齐会把它推到卡片另一侧。
  const incident = templateOf(readFileSync(resolve(SRC, 'incidents/IncidentModal.vue'), 'utf8'));
  assert.match(incident, /class="btn-row suspect-actions"/, '嫌疑块里的动作排不该被改成靠右');
  // `.btn-row` 本身必须保持中性（不写 justify-content）：概览的欢迎 callout、
  // 设置页的通知行与旁边的说明文字同属一段内容，给它右对齐就把文字顶走了。
  assert.equal(effectiveDeclaration(['btn-row'], RULES, 'justify-content'), null);
});

test('版本号是纯文字：没有 tag 图标、没有徽标外壳，贴着左缘', () => {
  // 2026-10-08 用户截图要求「移除 tag icon，版本号文字放大，靠最左边」。
  // 三件事各自会被别的原因悄悄改回去，所以分开钉：
  //   · 去掉徽标 → OverviewPanel 不该再引 VersionBadge（那段注释里原样写着
  //     它的名字，扫全文会把自己当成命中，所以扫剥掉注释后的脚本块）；
  //   · 靠最左 → `margin-left: 0` 必须显式钉住：徽标没了之后，胶囊曾经
  //     用来把首字推离左缘的那 5px 内边距也一起没了，但外层缩进不会自动归零；
  //   · 放大 / 主文字色 → 下面那条按值钉。
  assert.doesNotMatch(
    overview
      // 三种注释都要剥：HTML 注释（模板里解释「为什么去掉徽标」那段原样写着
      // VersionBadge）、CSS 块注释（`.kernel-version` 规则上方那段同样提到了
      // 它）、JS 行注释。少剥一种，判据就会把自己写的说明当成命中——本仓
      // 同一个坑踩过多次，每次都是扫全文。
      .replace(/\/\*[\s\S]*?\*\//g, '')
      .replace(/<!--[\s\S]*?-->/g, '')
      .replace(/^\s*\/\/.*$/gm, ''),
    /VersionBadge/,
    '概览的版本号不该再走徽标组件；设计稿的 .kernel-version 就是一段纯文字',
  );
  assert.doesNotMatch(templateOf(overview), /<VersionBadge|version-badge/);
  assert.equal(
    effectiveDeclaration(['kernel-version'], RULES, 'margin-left'),
    '0',
    '版本号必须贴左缘——去徽标后没有任何东西再负责这段缩进',
  );
  assert.equal(effectiveDeclaration(['kernel-version'], RULES, 'color'), 'var(--text)');
  assert.equal(effectiveDeclaration(['kernel-version'], RULES, 'font-weight'), '700');
});

function assertOverviewRouting(source) {
  // 2026-11-07：概览页只有一份骨架。切 DSH / MiniMax 换的是数据与可用动作，
  // 不再整页替换（用户要求：共用 UI 的范围控制到最小，别为每个内核各写一套）。
  const tpl = templateOf(source);
  // 可见性只有一份判据（kernel/experience.js）：构建能力且用户选了体验。面板
  // 自己读 VITE 旗子会让「体验关了但入口还在」——保存的偏好完全失效。
  assert.match(source, /import \{ mcodeExperience \} from '\.\.\/kernel\/experience\.js';/);
  assert.doesNotMatch(tpl, /<McodeOverviewCard/, '概览不许再按内核整页替换');
  assert.match(tpl, /<div class="overview-grid"[^>]*>/, '概览骨架必须常驻，切 tab 只换数据');
  assert.match(
    source,
    /const isMcode = computed\(\(\) => mcodeExperience\.value && family\.value === 'mcode'\)/,
    '数据源切换的判据只有一处，由体验开关与本页选择共同控制',
  );
  const grid = tpl.slice(tpl.indexOf('<div class="overview-grid"'));
  assert.doesNotMatch(grid, /instanceStore|kernelCaption|card-caption/, '概览栅格里不出现实例 caption');
  // 页头说明收进可聚焦 ⓘ，且说明的是「这一页」而不是某个内核（合同 §3.1）。
  assert.match(tpl, /class="head-tip-icon"[^>]*:aria-label="PAGE_DESC"/, '概览页头要有可聚焦的说明 ⓘ');
  assert.match(source, /const PAGE_DESC = '[^']+'/, '页头说明要有单一常量');
  // 2026-11-08 用户要求：概览页头的内核切换器**只作用于「当前内核」与「系统健康」**，
  // 今日用量与最近操作是两个内核共用的公共 UI。控制塔因此常驻，只有系统健康那
  // 两行按内核换数据源（由 isMcode 传入），需要关注仍只有 DSH 的数据源。
  assert.match(tpl, /<ControlTower\s+:is-mcode="isMcode"/, '控制塔常驻，系统健康按内核切数据源');
  const usageAt = tpl.indexOf('class="card usage-today-card"');
  assert.ok(usageAt > 0, '概览应有今日模型用量卡');
  // 模板已剥注释，收尾锚点取后面那张控制塔卡（两张卡之间只剩注释）。
  const usageCard = tpl.slice(usageAt, tpl.indexOf('<ControlTower', usageAt));
  assert.doesNotMatch(usageCard, /isMcode/, '今日模型用量是两内核共用的公共 UI，不许按内核分叉');
  assert.doesNotMatch(usageCard, /MiniMax/, '共用卡片里不该再有 MiniMax 专属占位');
  // 官网网页版与内核切换器同属页头下的动作排（合同 §8.1），都不在内核卡里。
  const headAt = tpl.indexOf('<div class="page-head">');
  const actionsAt = tpl.indexOf('<div class="overview-actions"');
  const gridAt = tpl.indexOf('<div class="overview-grid"');
  assert.ok(headAt > 0 && actionsAt > headAt && gridAt > actionsAt, '概览应有页头 → 动作排 → 主栅格');
  const head = tpl.slice(headAt, actionsAt);
  assert.doesNotMatch(head, /@click="toggleOfficialChat"/, '官网网页版已移出页头');
  const actions = tpl.slice(actionsAt, gridAt);
  assert.match(actions, /@click="toggleOfficialChat"[\s\S]*?>\s*官网网页版\s*<\/el-button>/, '官网网页版必须在页头下的动作排');
  assert.match(actions, /<FamilySwitch/, '内核切换器与官网网页版同属动作排');
  const kernelAt = tpl.indexOf('class="card kernel-card"');
  assert.ok(kernelAt > 0, '概览应有当前内核卡');
  const kernelCard = tpl.slice(kernelAt, usageAt);
  // 内核卡里还留着「官网网页版窗口」那枚次级入口，所以这里钉的是**整枚按钮文案**
  // 恰好是「官网网页版」的那一枚，不是子串。
  assert.doesNotMatch(kernelCard, />\s*官网网页版\s*<\/el-button>/, '官网网页版不许退回内核卡（它与选中的内核无关）');
  assert.match(source, /if \(!mcodeExperience\.value \|\| pageFamilies\.versions !== 'mcode'\) checkUpdates\(\)/);
  assert.doesNotMatch(source, /familyLabel/);
  assert.doesNotMatch(source, /loadInstances/);
  // 「不读 KernelStatus 的不存在字段」这条教训保留：`KernelStatus` 没有族名字段
  // 也没有实例 id 字段，从 kernel 上读它们取到的是 undefined，而
  // `undefined || …` 会静默落到兜底分支——门禁 [ipc-fields] 当场抓的就是这条。
  // 匹配的是「从 kernel 上取」这个形状，不是具体字段名：后者连注释里提一嘴都
  // 会误判成真实读取。
  assert.doesNotMatch(source, /kernel(\.value)?\.[a-z_]*family/i);
}

test('概览只有一份骨架：MiniMax 与 DSH 共用卡片，不显示实例 caption', () => {
  assertOverviewRouting(overview);
});

test('概览判据拒绝恢复整页分叉或拿 DSH 控制塔冒充 MiniMax', () => {
  const forked = overview.replace(
    '<div class="overview-grid"',
    '<McodeOverviewCard v-if="isMcode" />\n    <div class="overview-grid"',
  );
  assert.notEqual(forked, overview, '反向验证必须改到真实概览模板');
  assert.throws(() => assertOverviewRouting(forked), /概览不许再按内核整页替换/);

  const tower = overview.replace(/<ControlTower\s+:is-mcode="isMcode"/, '<ControlTower');
  assert.notEqual(tower, overview, '反向验证必须改到真实控制塔接线');
  assert.throws(() => assertOverviewRouting(tower), /控制塔常驻/);

  const gatedUsage = overview.replace(
    '<span class="usage-today-total"',
    '<span v-if="!isMcode" class="usage-today-total"',
  );
  assert.notEqual(gatedUsage, overview, '反向验证必须改到真实用量卡');
  assert.throws(() => assertOverviewRouting(gatedUsage), /今日模型用量是两内核共用的公共 UI/);

  const chatUnwired = overview.replace('@click="toggleOfficialChat"', '@click="noop"');
  assert.notEqual(chatUnwired, overview, '反向验证必须改到真实官网网页版接线');
  assert.throws(() => assertOverviewRouting(chatUnwired), /官网网页版必须在页头下的动作排/);

  const withoutTip = overview.replace(
    /<el-tooltip placement="bottom-start" effect="dark" :content="PAGE_DESC">[\s\S]*?<\/el-tooltip>/,
    '',
  );
  assert.notEqual(withoutTip, overview, '反向验证必须改到真实页头 ⓘ');
  assert.throws(() => assertOverviewRouting(withoutTip), /概览页头要有可聚焦的说明/);
});

/** 控制塔的作用域：系统健康前两行按内核切，需要关注 / 最近操作归壳自己。 */
function assertTowerScope(tower) {
  assert.match(tower, /const props = defineProps\(\{\s*isMcode: \{ type: Boolean, default: false \}/);
  const healthBlock = tower.slice(tower.indexOf('const health = computed'), tower.indexOf('const healthCaption'));
  // 四行读数、前两行各带两条分支，所以是 6 次 cell() 调用。
  assert.equal((healthBlock.match(/\bcell\('/g) || []).length, 6, '系统健康仍是四行（前两行按内核二分）');
  assert.match(healthBlock, /props\.isMcode\s*\n?\s*\? cell\('wiring'/, '插件接线那一行按内核切数据源');
  assert.match(healthBlock, /props\.isMcode\s*\n?\s*\? cell\('skills'/, '技能注册那一行按内核切数据源');
  for (const key of ["cell('logs'", "cell('snapshot'"]) {
    const at = healthBlock.indexOf(key);
    assert.ok(at > 0, `系统健康缺少 ${key}`);
    assert.doesNotMatch(
      healthBlock.slice(at, healthBlock.indexOf('\n', at)),
      /isMcode/,
      `${key} 那一行是壳自己的账，不该按内核分叉`,
    );
  }
  // 状态词映射只在 mcode.js 定义一份：技能页 2026-11-09 移除总开关后不再展示它，
  // 概览是唯一消费方；以后再加消费方仍要复用这同一份映射，不许各写一份。
  assert.match(tower, /import \{ mcode, mcodeSkillsState \} from '\.\.\/kernel\/mcode\.js'/);
  assert.match(tower, /mcodeSkillsState\(mcode\.view\)/);
  // 需要关注与最近操作都是壳自己的账（事故 / Node / 预检 / 设置告警与诊断运行记录），
  // 两个内核共用；模板里因此不该出现任何按内核分叉的守卫（系统健康的数据源切在
  // 脚本里，不靠模板分支）。
  const towerTpl = templateOf(tower);
  assert.match(towerTpl, /v-if="attentionAll\.length"/, '需要关注属于公共 UI，MiniMax 下也要显示');
  assert.equal(
    (towerTpl.match(/\bisMcode\b/g) || []).length,
    0,
    '控制塔模板里不许按内核分叉：需要关注与最近操作都是公共 UI',
  );
}

test('系统健康按内核切前两行，需要关注与最近操作仍归壳自己', () => {
  assertTowerScope(controlTower);
});

test('控制塔作用域判据拒绝回退到按内核整卡分叉', () => {
  const attentionBack = controlTower.replace(
    'v-if="attentionAll.length"',
    'v-if="!isMcode && attentionAll.length"',
  );
  assert.notEqual(attentionBack, controlTower, '反向验证必须改到真实模板');
  assert.throws(
    () => assertTowerScope(attentionBack),
    /需要关注属于公共 UI|不许按内核分叉/,
  );

  const wiringBack = controlTower.replace(
    "props.isMcode\n    ? cell('wiring'",
    "false\n    ? cell('wiring'",
  );
  assert.notEqual(wiringBack, controlTower, '反向验证必须改到真实系统健康首行');
  assert.throws(() => assertTowerScope(wiringBack), /插件接线那一行按内核切数据源/);

  const activityBack = controlTower.replace(
    'class="diag-card diag-card--tower diag-card--activity"',
    'v-if="isMcode" class="diag-card diag-card--tower diag-card--activity"',
  );
  assert.notEqual(activityBack, controlTower, '反向验证必须改到真实最近操作卡');
  assert.throws(() => assertTowerScope(activityBack), /不许按内核分叉/);
});

test('「当前内核」的常规启停已并入内核胶囊，卡头只保留异常恢复与安装入口', () => {
  // 扫模板不扫全文：卡片头里的注释也写着「官网网页版」（解释它为什么搬走），
  // 按整份源码扫就会把维护者写的说明当成真实按钮。
  const tpl = templateOf(overview);
  const actionsAt = tpl.indexOf('<div class="overview-actions"');
  const gridAt = tpl.indexOf('<div class="overview-grid"');
  const actionsBlock = tpl.slice(actionsAt, gridAt);
  assert.match(actionsBlock, /:actions="familyActions"/, '内核切换器必须接入按内核的启停动作');
  assert.match(actionsBlock, /class="kernel-single-control"/, '体验关时仍须渲染 DeepSeek 单内核启停胶囊');
  const headStart = tpl.indexOf('<div class="card-head">');
  assert.ok(headStart > 0, '概览页第一张卡应是「当前内核」');
  const head = tpl.slice(headStart);
  const headBlock = head.slice(0, head.indexOf('<div class="kernel-summary">'));
  assert.match(headBlock, /<div class="card-head">\s*<h2 class="kernel-title">/);
  assert.match(headBlock, /<div class="kernel-header-actions">/);
  assert.doesNotMatch(headBlock, /card-head-left/, '卡头不该再有「标题 + 按钮」那个左栏包裹层');
  assert.doesNotMatch(headBlock, />\s*工作台\s*<\/el-button>/, '常规启停已并入内核胶囊，卡头不再重复放「工作台」按钮');
  assert.match(headBlock, /@click="discardMcodeRunRecord"/, '异常态清理残留记录仍留在卡头');
  assert.match(headBlock, /@click="stopMcode"/, '异常态重试停止仍留在卡头');
  assert.match(headBlock, /@click="goVersions"/, '未安装态安装内核仍留在卡头');
  assert.doesNotMatch(headBlock, /官网网页版/, '官网网页版已提到页头，不再属于内核卡');
});

test('版本号 20px / 700（设计稿 18px，用户要求再放大一档）；摘要块内边距 13px 0 12px', () => {
  const style = scopedStyle(overview);
  assert.equal(effectiveDeclaration(['kernel-version'], RULES, 'font-size'), 'var(--fs-10)');
  // `align-items: start` 原先挂在 `.kernel-summary`（那时它是 flex）。2026-10-08
  // 次级入口搬进来后它变成两行网格，纵向对齐的责任落到 `.kernel-summary-main`
  // 的 `align-items: center`——按钮与版本号同高时居中才好看，靠上会错半格。
  // 这里跟着搬：钉在旧选择器上会得到 null，钉在新选择器上才是活的断言。
  assert.equal(effectiveDeclaration(['kernel-summary-main'], RULES, 'align-items'), 'center');
  assert.equal(effectiveDeclaration(['kernel-summary'], RULES, 'padding'), '13px 0 12px');
  assert.ok(style.includes('kernel-summary'), 'scoped 块应包含 kernel-summary');
});

test('两格指标：1fr 两列；分割线都是「两边细中间粗」的 2px 刻蚀线', () => {
  assert.equal(effectiveDeclaration(['metrics'], RULES, 'grid-template-columns'), 'repeat(2, minmax(0, 1fr))');
  const style = scopedStyle(overview);
  // 用户先定了「2px 纯黑」，随后指出**两端收细必须保留**——收细是几何、颜色是
  // token，两件事互不相干，中途把它们一起退回成一根直的线是错的组合。原生 border
  // 全部退场：border 没法 clip，直线与收细只能二选一。
  // 卡头底线已收进 theme.css 的全局刻蚀线标准（.card-head 分组伪元素），
  // 这张卡不再有 scoped 覆写；这里钉的是概览私有的两条：指标上边线 + 竖线。
  assert.equal(effectiveDeclaration(['metrics'], RULES, 'border-top'), '0');
  assert.equal(effectiveDeclaration(['metric', 'metric'], RULES, 'border-left'), null);
  assert.doesNotMatch(style, /\.kernel-card \.card-head/, '卡头线已归全局标准，scoped 里不该再写一份');
  // 三处收细线各自钉住：**高度 2px + 颜色读 token + clip-path 的六边形**。
  // 只钉 clip-path 的话把 height 改成 0、线就没了，判据照样绿——所以三条都要。
  const H_TAPER = 'polygon\\(0 50%, 20% 0, 80% 0, 100% 50%, 80% 100%, 20% 100%\\)';
  for (const sel of [/(\.metrics::before)/]) {
    const selText = sel.source.replace(/[()]/g, '');
    const rule = new RegExp(`${selText}\\s*\\{([^}]*)\\}`, 's').exec(style);
    assert.ok(rule, `找不到 ${selText} 规则`);
    assert.match(rule[1], /height:\s*2px;/, `${selText} 必须 2px 粗`);
    assert.match(rule[1], /background:\s*var\(--divider-strong\)/, `${selText} 必须读 --divider-strong`);
    assert.match(rule[1], new RegExp(`clip-path:\\s*${H_TAPER}`), `${selText} 必须两端收细`);
  }
  // 竖线横过来，六边形转 90°，且**收细比横线短**——那一格只有几十像素高，按横线
  // 那 20% 去收两端就各削掉十几像素，出来是一片叶子而不是一道线。
  const v = /\.metric \+ \.metric::before\s*\{([^}]*)\}/s.exec(style);
  assert.ok(v, '找不到 .metric + .metric::before 规则');
  assert.match(v[1], /width:\s*2px;/);
  assert.match(v[1], /background:\s*var\(--divider-strong\)/);
  assert.match(v[1], /clip-path:\s*polygon\(50% 0, 100% 22%, 100% 78%, 50% 100%, 0 78%, 0 22%\)/);
  // **不许退回渐变遮罩**：mask / linear-gradient 改的是透明度不是粗细，两端是「淡到
  // 看不见」而不是「细」，在 2px 这个尺度上几乎分不出来——用户要的是收细本身。
  // **先剥注释**：上面那段解释「为什么不能用 mask-image」的中文注释里正写着
  // `mask-image` 这个词，不剥就会红在自己写的解释上（判据扫模板不扫全文那条规矩）。
  assert.doesNotMatch(
    stripComments(style),
    /mask-image|mask:\s|linear-gradient\([^)]*transparent/,
    '收细只能用 clip-path，渐变遮罩只是透明度不是粗细',
  );
  // 概览另外两张卡（系统健康 / 最近操作 / 需要关注）的卡头线在 **diagnostics.css**
  // 里，不在 OverviewPanel 的 scoped 块——`.diag-card__title` 是共享类，收细只加在
  // `--tower` 上，那 5 个独立诊断窗口不受影响。同一个六边形因此在两个文件里各写
  // 一次，两边都要钉住，否则只改一处就会出现同屏两种收细比例。
  const diag = readFileSync('ui/src/diagnostics/diagnostics.css', 'utf8');
  const tHead = /\.diag-card--tower \.diag-card__title\s*\{([^}]*)\}/s.exec(diag);
  assert.ok(tHead, 'diagnostics.css 里要有 .diag-card--tower .diag-card__title 规则');
  // 块标题与概览其余卡头齐平：读 token，不是写死 17px——token 改了要一起跟着改。
  assert.match(tHead[1], /font-size:\s*var\(--fs-block-heading\)/, '系统健康 / 最近操作的块标题要与概览其余齐平');
  assert.match(tHead[1], /border-bottom:\s*0;/, '卡头线换成了伪元素，border 必须退场');
  const tLine = /\.diag-card--tower \.diag-card__title:not\(\.diag-card__title--bare\)::before\s*\{([^}]*)\}/s.exec(diag);
  assert.ok(tLine, 'diagnostics.css 里要有带 :not(--bare) 的卡头 ::before');
  assert.match(tLine[1], /height:\s*2px;/);
  assert.match(tLine[1], /background:\s*var\(--divider-strong\)/);
  assert.match(tLine[1], new RegExp(`clip-path:\\s*${H_TAPER}`), '控制塔的卡头线收细比例要与概览其余三条一致');
  // **线必须只画给有内容的标题**：`:not(--bare)` 是这里的关键——分割线从 border
  // 换成伪元素之后，只清 `border-bottom: 0` 那条**照样会画出一条线**，而
  // 「最近操作」空态那段注释花了好几轮力气就是为了消掉这份空白。
  assert.doesNotMatch(
    diag,
    /\.diag-card--tower \.diag-card__title::before/,
    '伪元素选择器必须带 :not(--bare)，否则空态会多出一条线',
  );
  // `--divider-strong` **明暗各一档**。这条断言的形状跟着决定改过五轮，值一下就记
  // 在这里，因为**每次改判的原因都不同**：
  //   · 一轮钉「两套的值必须不同」（用户要求暗色取白时）；
  //   · 二轮钉「html.dark 里不许再声明」（用户改回明暗同值 #212121 时）；
  //   · 三轮钉「两套都声明，且各自都要**看得见**」（2026-10-09 暗色分档：#212121
  //     压在暗色卡面上 1.19:1，等于没有）；
  //   · 四轮钉「浅色那一档退回主题墨色族」（2026-10-10 用户报浅色下
  //     「分割线颜色不协调」：#212121 是无彩近黑，压在白卡上 16.1:1，比正文还重，
  //     一条线抢过整块卡头的视线；当时取 --text-secondary 同档的 #51627e）；
  //   · 五轮（现在）钉「浅色那一档换到 Kami 暖墨」（2026-11-01 亮色主题换纸墨体系：
  //     冷蓝灰 #51627e 与羊皮纸底不搭，改取暖墨灰 #6f695d；对卡面 5.17:1，仍满足
  //     「比描边重、比正文轻」）。
  // 第三轮不是把二轮反过来就完了：光断言「两套不一样」太弱——换成另一个同样不一样的
  // 深灰照样绿，而 #212121 在暗色下正是这个下场（压在卡面上 1.19:1，等于没有）。
  // 同样的道理反过来也成立：`--shadow` / `--shadow-pop` 两个 token 当初都声明了、
  // 一个字面值都没写错，却因为 0 个消费方而整套界面读不出边缘。所以判据是**算出来的
  // 对比度**，不是字面值相等与否。
  // （段块提取用正则字面量 .match()，不用 new RegExp('…') 拼串——后者会被安全
  // 扫描误判成命令注入、拦下整份文件的写入；两者语义相同。）
  const rootBlock = themeCss.match(/:root\s*\{([\s\S]*?)\n\}/m);
  assert.ok(rootBlock, 'theme.css 里要有 :root 段');
  const darkBlock = themeCss.match(/html\.dark\s*\{([\s\S]*?)\n\}/m);
  assert.ok(darkBlock, 'theme.css 里要有 html.dark 段');
  const hexIn = (block, name, where) => {
    const m = new RegExp(`${name}:\\s*(#[0-9a-f]{3,8});`, 'i').exec(block);
    assert.ok(m, `${where} 缺 ${name}`);
    return m[1].toLowerCase();
  };
  const lightDivider = hexIn(rootBlock[1], '--divider-strong', ':root');
  const darkDivider = hexIn(darkBlock[1], '--divider-strong', 'html.dark');
  const lightCard = hexIn(rootBlock[1], '--surface', ':root');
  const darkCard = hexIn(darkBlock[1], '--surface', 'html.dark');
  const darkBorder = hexIn(darkBlock[1], '--border', 'html.dark');
  const lightBorder = hexIn(rootBlock[1], '--border', ':root');
  const lightText = hexIn(rootBlock[1], '--text', ':root');
  assert.equal(lightDivider, '#6f695d', '浅色那一档是 Kami 暖墨灰（2026-11-01 换纸墨体系；冷蓝灰 #51627e 与羊皮纸不搭）');
  assert.notEqual(darkDivider, lightDivider, '暗色必须另给一档，否则那条线在暗色下看不见');
  assert.ok(
    contrastRatio(darkDivider, darkCard) >= 1.5,
    `暗色分割线压在卡面上只有 ${contrastRatio(darkDivider, darkCard).toFixed(2)}:1，读不出来（门槛 1.5）`,
  );
  // 角色不许糊：结构线必须比卡片描边更重。暗色下「更重」是更亮而不是更深。
  assert.ok(
    contrastRatio(darkDivider, darkCard) > contrastRatio(darkBorder, darkCard),
    `暗色分割线（${darkDivider}）要比描边（${darkBorder}）更重，否则两者角色分不开`,
  );
  assert.ok(
    contrastRatio(lightDivider, lightCard) >= 1.5,
    `浅色分割线压在卡面上只有 ${contrastRatio(lightDivider, lightCard).toFixed(2)}:1`,
  );
  // 浅色的角色分层比暗色多一头：线要比正文**轻**。#212121 那档 16.1:1 压过正文
  // #141413 的 17.5:1——线抢过文字的视线，正是用户报的「不协调」。
  assert.ok(
    contrastRatio(lightDivider, lightCard) > contrastRatio(lightBorder, lightCard),
    `浅色分割线（${lightDivider}）要比描边（${lightBorder}）更重，否则两者角色分不开`,
  );
  assert.ok(
    contrastRatio(lightDivider, lightCard) < contrastRatio(lightText, lightCard),
    `浅色分割线（${lightDivider}）不能比正文（${lightText}）还重——线压过文字就是又一轮「不协调」`,
  );
  // theme.css 的全局 `.metric` 曾给它描边 + 底色，把指标格变成独立卡片。
  // 它已经删除，这条断言守的是「别把它当成可用原语再加回来」。
  assert.equal(effectiveDeclaration(['metric'], RULES, 'border'), null);
  assert.equal(effectiveDeclaration(['metric'], RULES, 'background'), null);
  assert.equal(effectiveDeclaration(['metric'], RULES, 'padding'), null);
  // Element Plus 的 small 按钮左右各 11px，指标格里「标签 + 动作」放不下会折行。
  // 2026-10-31「今日用量」迁到独立卡片后，这一排只剩 Node.js 的
  // 「重新检测」与数据目录的「打开」两枚动作；收紧内边距仍按同一条规则走
  // （它管的是这一排动作按钮的横向留白，不随按钮数量变）。
  // `:deep()` 是编译期伪类，工具的主语 token 匹配接不住它（`:deep` 会被当成
  // 一个不存在的类）。这条判据直接读 scoped 块里的那条规则原文。
  assert.match(
    scopedStyle(overview),
    /\.metrics :deep\(\.el-button\)\s*\{[^}]*padding-left:\s*4px;[^}]*padding-right:\s*4px;/s
  );
});

test('指标格的动作按钮：统一 accent 色 + 600 字重 + 16px 图标槽（设计稿 .text-action）', () => {
  // 2026-10-08 用户截图指出指标格按钮「颜色字体大小」没对齐稿子。真因有二：
  //   · **配色两套**：当年只有「模型用量」带 `type="primary"` 走 accent 蓝，
  //     「重新检测」与「打开」没带，于是同一排三个同级入口里一枚蓝两枚黑
  //     （「模型用量」按钮 2026-10-28 已迁到「用量分析」页，这条规则仍管着
  //     Node.js 与数据目录两枚动作）；
  //   · **图标太小**：EP 的 `.el-icon` 是 `font-size: inherit`，按钮 11px
  //     把图标一起缩到 11px，认不出是检测 / 图表 / 文件夹。
  // 稿子的 `.button.text-action` 给的是 `color: var(--accent)` / 11px / 600，
  // `.button-icon` 是 16×16 的槽。
  const style = scopedStyle(overview);
  const btnRule = style.match(/\.metrics :deep\(\.el-button\)\s*\{([^}]*)\}/s);
  assert.ok(btnRule, '找不到 .metrics :deep(.el-button) 规则');
  assert.match(btnRule[1], /color:\s*var\(--accent\)/, '同一排按钮必须同一个 accent 色');
  assert.match(btnRule[1], /font-weight:\s*600/, '设计稿 .text-action 是 600 字重');
  assert.match(btnRule[1], /font-size:\s*var\(--fs-5\)/);
  assert.match(
    style,
    /\.metrics :deep\(\.el-button \.el-icon\)\s*\{\s*font-size:\s*var\(--fs-7\);/,
    '图标槽必须是 16px（设计稿 .button-icon.ui-icon 的 flex: 0 0 16px）',
  );
  // 配色统一之后，模板上就不该再有人手动挂 `type="primary"` —— 漏一个就又
  // 变回一枚蓝两枚黑，而它不会报任何错。切片从 `<div class="metrics">` 到紧跟其后
  // 的 `<el-alert`（那一段就是指标格本身），不按 `</div>` 数层数。
  const tpl = templateOf(overview);
  const from = tpl.indexOf('<div class="metrics">');
  assert.ok(from > 0, '概览模板里要有两格指标');
  const metricsBlock = tpl.slice(from, tpl.indexOf('<el-alert', from));
  assert.doesNotMatch(metricsBlock, /type="primary"/, '配色归 CSS 管，模板上不该再挂 type="primary"');
});

test('高度分三档且每一档都有消费方：卡片 / 浮层 / 窗口', () => {
  // 这条守的是一个**静默失效**：2026-10-09 之前 `--shadow` 与 `--shadow-pop` 都
  // 声明了，字面值也没写错，却全仓 0 个 `var()` 引用——于是整个面板只有窗口轮廓与
  // 调试浮球带 box-shadow，61 个 `.card` 全是纯平，用户报「看不出边缘感」。
  // build 绿、测试绿、token 查得到，三样都成立而功能不存在。**光有声明不构成证据。**
  const css = stripComments(themeCss);

  // ① 声明了却没有消费方的 token：查 `var(--名字)` 在全树有没有第二处出现。
  //    theme.css 之外也可能有组件在用，所以扫整个 src 而不是只扫 theme.css。
  //    **`--el-` 开头的不查**：那批是给 Element Plus 消费的覆写值，引用它们的
  //    `var()` 在库自己的 CSS 里（本仓自然一个都没有），把它们算成孤儿会得到三十几条
  //    与本条判据无关的红。
  const wholeUi = [themeCss, ...readdirSync(SRC, { recursive: true })
    .filter((f) => /\.vue$|\.js$|\.css$/.test(f))
    .map((f) => readFileSync(resolve(SRC, f), 'utf8'))].join('\n');
  const declared = [...css.matchAll(/(?:^|[;{\s])(--[a-z0-9-]+):/g)].map((m) => m[1]);
  // `--brand-deepseek` 是品牌图形原色，消费方是 Rust 下发的官网对话页签颜色
  // （`OFFICIAL_CHAT_BRAND_COLORS`）与本地 SVG 标志，不是 CSS 文字色；文字用
  // 可读蓝 `--brand-deepseek-text`。它仍由 officialChatTabs 的跨语言判据钉住。
  const GRAPHIC_ONLY_TOKENS = new Set(['--brand-deepseek']);
  const orphans = [...new Set(declared)]
    .filter((name) => !name.startsWith('--el-'))
    .filter((name) => !GRAPHIC_ONLY_TOKENS.has(name))
    .filter((name) => !wholeUi.includes(`var(${name})`));
  assert.deepEqual(orphans, [], `这些 token 声明了却没有任何 var() 引用：${orphans.join(', ')}`);

  // ② 三档各自接到该接的层上。卡片读 --shadow-card；弹窗与消息框走库变量而不是
  //    直接写 box-shadow——同名自定义属性写在元素自己身上才赢得过从 html 继承的值
  //    （`.el-dialog` 规则里就声明着 `--el-dialog-box-shadow`，写到 :root 等于没写）。
  assert.match(css, /\.card\s*\{[^}]*box-shadow:\s*var\(--shadow-card\)/, '.card 必须有高度');
  assert.match(
    css,
    /\.el-overlay-dialog \.el-dialog\s*\{[^}]*--el-dialog-box-shadow:\s*var\(--shadow\)/s,
    '弹窗要走 --shadow（近段环 + 两段落影），不是库默认的单层柔光',
  );
  assert.match(
    css,
    /\.el-message-box\s*\{[^}]*--el-messagebox-box-shadow:\s*var\(--shadow\)/s,
    '确认框与弹窗同一档高度',
  );

  // ③ 暗色的近段必须是**浅色环**。纯黑落影压在深色底上等于没有——这正是改造前
  //    暗色弹窗读成「一团发光的雾」的原因，所以这一条只钉暗色那一份。
  const darkBlock = /html\.dark\s*\{([\s\S]*?)\n\}/m.exec(themeCss);
  assert.ok(darkBlock, 'theme.css 里要有 html.dark 段');
  const darkShadow = /--shadow:\s*([^;]+);/.exec(darkBlock[1]);
  assert.ok(darkShadow, 'html.dark 缺 --shadow');
  assert.match(
    darkShadow[1],
    /0\s+0\s+0\s+1px\s+rgb\(255\s+255\s+255/,
    '暗色浮层的近段必须是浅色环，否则边缘读不出来',
  );
  // 暗色卡片同样不能是纯平的一块。**判据钉的是「边缘读得出来」这个结果，不是
  // 「顶边有没有那道 inset 高光」这个形状**——形状换过两次，每次理由不同：
  //   · 一轮（2026-10-09）：暗色下没有天然落影可看，于是给 `--shadow-card` 加了
  //     一道 `inset 0 1px 0 rgb(255…)` 顶边高光；
  //   · 二轮（现在，2026-10-10 深蓝改造）：换用设计 token 规范的
  //     `--ds-shadow-card`（`0 4px 16px rgba(0,0,0,.16)`），inset 高光一并撤掉。
  //     规范明确「暗色主要通过明度、边框和背景层次表现卡片结构」「不建议大量使用
  //     霓虹外发光」——而那道白顶边在深蓝卡面上正是霓虹。
  // 按记忆里那条「钉结果不钉形状」的纪律，这里改成两条可算的判据：卡片有一层
  // 真实的落影（不是 none），且**描边对自身卡面读得出来**（边缘由描边承担）。
  const darkCardShadow = /--shadow-card:\s*([^;]+);/.exec(darkBlock[1]);
  assert.ok(darkCardShadow, 'html.dark 缺 --shadow-card');
  assert.match(
    darkCardShadow[1],
    /0\s+\d+px\s+(?:1[6-9]|[2-9]\d)px/, // 有落影：纵向偏移 + 一层带模糊半径的扩散
    '暗色卡片必须有一层柔和落影，不能是纯平的一块',
  );
  const hexIn = (name, where) => {
    const m = new RegExp(`${name}:\\s*(#[0-9a-f]{3,8});`, 'i').exec(darkBlock[1]);
    assert.ok(m, `${where} 缺 ${name}`);
    return m[1].toLowerCase();
  };
  const darkCard = hexIn('--surface', 'html.dark');
  const darkBorder = hexIn('--border', 'html.dark');
  assert.ok(
    contrastRatio(darkBorder, darkCard) >= 1.3,
    `暗色卡片描边压在卡面上只有 ${contrastRatio(darkBorder, darkCard).toFixed(2)}:1，` +
      `边缘读不出来（门槛 1.3）——撤掉顶边高光后，描边就是唯一的边缘来源`,
  );
});

test('指标标题与值取设计稿的 11px muted / 12px 600 text', () => {
  assert.equal(effectiveDeclaration(['metric-label'], RULES, 'font-size'), 'var(--fs-5)');
  assert.equal(effectiveDeclaration(['metric-label'], RULES, 'color'), 'var(--text-muted)');
  assert.equal(effectiveDeclaration(['metric-value'], RULES, 'font-size'), 'var(--fs-5)');
  assert.equal(effectiveDeclaration(['metric-value'], RULES, 'font-weight'), '600');
  assert.equal(effectiveDeclaration(['metric-value'], RULES, 'color'), 'var(--text)');
});

test('「数据目录」那一格指向应用根 ~/.dsh-xlink，实例目录退到 title', () => {
  // 2026-10-08 用户定的：那一格显示与「打开」都指向 `~/.dsh-xlink` 根目录。
  // 实例目录 `~/.dsh-xlink/<family>/desktop/` 在 141px 的格子里被 `display_short`
  // 截成 `~/.dsh-xlink/dsh/…`，尾巴上的省略号看着像一条坏掉的路径。
  assert.match(
    overview,
    /kernel\.value\.xlink_home/,
    '这一格读 KernelStatus.xlink_home，不再读 data_dir',
  );
  assert.match(
    templateOf(overview),
    /class="metric-value metric-value--path"[\s\S]*?当前工作区/,
    '实例目录仍要出现在 title 里——一个信息都不许丢',
  );
});

// --- 套餐用量（「用量分析」页的上半屏）---------------------------------------
//
// Kami 合同 §8.2：套餐改**整宽横向行**，厂商 / 内容 minmax(200,1fr) /
// 重置与更新时间；不再是「一格一家」的三列卡片。
// 2026-11-10 用户要求刷新胶囊跟厂商名：厂商列放到 210，时间列收到 180。
// 2026-10-28：这张卡从概览整体迁到侧栏「用量分析」页，模板与 scoped 样式都
// 住在 `ui/src/subscription/SubscriptionUsageCard.vue`；判据读那份文件。

test('用量分析页套餐卡改为双列 Bento 卡片布局：余额与额度分网格，卡片带纸墨表面', () => {
  assert.equal(
    effectiveDeclaration(['plan-balance-grid'], RULES, 'grid-template-columns'),
    'repeat(2, minmax(0, 1fr))',
  );
  assert.equal(
    effectiveDeclaration(['plan-quota-grid'], RULES, 'grid-template-columns'),
    'repeat(2, minmax(0, 1fr))',
  );
  assert.equal(effectiveDeclaration(['plan-provider'], RULES, 'border-radius'), 'var(--radius-card)');
  assert.equal(effectiveDeclaration(['plan-provider'], RULES, 'background'), 'var(--surface-raised)');
  assert.match(
    stripComments(scopedStyle(subscriptionCard)),
    /\.plan-table\s*\{/,
    '卡片网格规则应住在 SubscriptionUsageCard 的 scoped 块',
  );
});

test('额度行是一行栅格「名称 32px | 进度条 1fr | 百分比 64px」，不是两行', () => {
  assert.equal(
    effectiveDeclaration(['plan-tier-row'], RULES, 'grid-template-columns'),
    '32px minmax(0, 1fr) 64px',
  );
  assert.equal(effectiveDeclaration(['plan-bar'], RULES, 'height'), '6px');
  // 百分比在条外右对齐；曾经它被绝对定位压在条中央（`.plan-bar-percent`），
  // 那条规则连同它的 10px 条高一起是为了「条内能塞下文字」才存在的。
  assert.equal(effectiveDeclaration(['plan-bar-percent'], RULES, 'position'), null);
  assert.ok(subscriptionCard.includes('class="plan-tier-value"'), '套餐卡模板应渲染条外百分比');
});

test('余额区总额是 18px 粗体主读数，赠金 / 充值降到第二行 13px', () => {
  assert.equal(effectiveDeclaration(['plan-balance-total'], RULES, 'font-size'), 'var(--fs-9)');
  assert.equal(effectiveDeclaration(['plan-balance-total'], RULES, 'font-weight'), '700');
  assert.equal(effectiveDeclaration(['plan-balance-label'], RULES, 'font-size'), 'var(--fs-4)');
  assert.equal(effectiveDeclaration(['plan-balance-detail'], RULES, 'font-size'), 'var(--fs-4)');
});

// --- 侧栏 -----------------------------------------------------------------
//
// 设计稿底部是一行：标签 + 版本徽标 + 26px 方钮 + 34px 拨杆。主题开关是
// **拨杆**（本体无图标，只有一颗 14px 圆点），不是「月亮 / 太阳」图标按钮。

test('侧栏主题单按钮循环切换三种模式，保留当前图标与切换提示', () => {
  assert.match(sidebar, /@click="setTheme\(nextTheme.value\)"/);
  assert.match(sidebar, /:is="themeIcons\[theme\]"/);
  assert.match(sidebar, /:title="themeTip" :aria-label="themeTip"/);
  assert.doesNotMatch(templateOf(sidebar), /<el-dropdown/);
  assert.match(sidebar, /\+ 1\) % themeOptions.length/);
});

test('底部控件行固定三个方形控件：收起 / 刷新 26×22', () => {
  assert.equal(effectiveDeclaration(['sidebar__icon-btn'], RULES, 'width'), '26px');
  assert.equal(effectiveDeclaration(['sidebar__icon-btn'], RULES, 'height'), '22px');
  assert.equal(effectiveDeclaration(['sidebar__icon-btn'], RULES, 'padding'), '0');
  // 2026-11-30 用户要求「任务栏 icon 也扩大」：方钮图标 14 → 17px。主题按钮是
  // Lucide，size="1em" 跟同一档字号，不写第二个尺寸。
  assert.equal(effectiveDeclaration(['sidebar__icon-btn'], RULES, 'font-size'), 'var(--fs-8)');
  assert.match(sidebar, /<component :is="themeIcons\[theme\]" size="1em" \/>/);
  // 三个控件：收起开关（2026-10-07 从品牌行挪来）+ 刷新 + 主题拨杆。
  assert.equal((sidebar.match(/class="sidebar__icon-btn"/g) || []).length, 2, '收起与刷新共用 26×22 方钮');
  assert.equal((sidebar.match(/class="sidebar__theme-btn sidebar__icon-btn"/g) || []).length, 1);
});

// 侧栏底部几条判据共用的小工具：按 class 找模板 AST 节点。
// 模板注释已由 `templateOf` 剥掉，但这里直接吃 `parse()` 的 AST，注释本来就不会
// 进 children，两者不冲突。
const astHasClass = (node, value) =>
  (node.props || []).some((p) => p.name === 'class' && p.value?.content === value);
const astClassOf = (node) =>
  (node.props || []).find((p) => p.name === 'class' && p.value?.content)?.value.content;
function astFindAll(node, predicate, out = []) {
  for (const child of node.children || []) {
    if (predicate(child)) out.push(child);
    astFindAll(child, predicate, out);
  }
  return out;
}

// 2026-10-20 用户截图：底部只有一行时，224px 里「标签 + 版本号 + 三个方钮」
// 放不下，版本号被截成「0.5.8-r…」——dev 构建的「（dev）」后缀整段看不见，
// 而那个后缀正是 dev / release 的唯一区分标记。先把底部拆成两行。
//
// 2026-10-21 用户再改排布：**第一行放三枚方钮（收起 / 刷新 / 主题）并左对齐贴到
// 左边**，标签与版本号下移。2026-11-12 用户要求删掉「桌面端」文字标签——第二行
// 只剩版本号（这行数字是谁的版本不再用文字标注）。
//
// 判据**结构 + 样式一起钉**：只钉 `flex-direction: column` 是假绿——把版本号
// 塞回控件行、或让 footer 换回 row 时，CSS 一个字不动也查不出来。所以模板侧
// 用 @vue/compiler-sfc 的 AST 判父子关系（第一行必须是控件组、第二行必须是
// 版本号，且控件组里不许混进版本行），CSS 侧判生效的 flex 方向与控件组的左对齐。
test('侧栏底部两行：第一行三枚方钮左对齐，第二行只剩版本号（2026-11-12 删标签）', () => {
  assert.equal(effectiveDeclaration(['sidebar__footer'], RULES, 'flex-direction'), 'column');
  // 控件组**左对齐贴左缘**：原先它与标签同处一行、被 space-between 推到右缘。
  assert.equal(effectiveDeclaration(['sidebar__footer-actions'], RULES, 'justify-content'), 'flex-start');
  assert.equal(effectiveDeclaration(['sidebar__footer-actions'], RULES, 'display'), 'flex');
  // 第二行的 `display` 走**规则文本**而不是层叠工具：收起态那条
  // `.sidebar.is-collapsed .sidebar__footer-meta { display: none }` 的主语同样是
  // `.sidebar__footer-meta`，特异度更高，会把展开态的值盖成 none——工具答的是
  // 「收起态那一下」，不是这里的展开态基线（同一条判据里收起态另有断言）。
  const metaRule = stripComments(themeCss).match(/\.sidebar__footer-meta \{([^}]*)\}/);
  assert.ok(metaRule, '找不到 `.sidebar__footer-meta` 规则');
  assert.match(metaRule[1], /display:\s*flex/);

  const { descriptor } = parse(sidebar);
  const footer = astFindAll(descriptor.template.ast, (node) => astHasClass(node, 'sidebar__footer'))[0];
  assert.ok(footer, '找不到 .sidebar__footer 节点');
  const footerKids = footer.children.filter((node) => node.type === 1);
  assert.deepEqual(
    footerKids.map(astClassOf),
    ['sidebar__footer-actions', 'sidebar__footer-meta'],
    '底部两行：第一行控件组、第二行「标签 + 版本号」——顺序反了就是排布又变了',
  );

  const actionsKids = footerKids[0].children.filter((node) => node.type === 1);
  assert.equal(actionsKids.length, 3, '收起 / 刷新 / 主题三个控件收在同一组里');
  assert.ok(actionsKids.every((node) => node.tag === 'button'));
  assert.deepEqual(
    actionsKids.map(astClassOf),
    ['sidebar__icon-btn', 'sidebar__icon-btn', 'sidebar__theme-btn sidebar__icon-btn'],
    '控件组里不许混进版本行——版本号另起一行',
  );

  // 第二行只有版本号：「桌面端」文字标签 2026-11-12 用户要求删除，删不干净
  // （或又把标签塞回来）这里会红。行内不再有文字标签，dev / release 的身份
  // 由版本串自己的「（dev）」后缀表达。
  const metaKids = footerKids[1].children.filter((node) => node.type === 1);
  assert.deepEqual(metaKids.map(astClassOf), ['version-badge'], '第二行只剩版本号');
});

// 2026-10-20 用户要求「版本号前面加个 tag 的 icon」。图标走 Lucide：EP 的
// `PriceTag` 缩到 13px 糊成一颗黑点，认不出是「标签」（2026-10-08 概览版本号
// 那处踩过同一个坑，注释留在 OverviewPanel.vue）。它是装饰图形——版本字符串
// 本身才是信息，所以对读屏隐藏。
test('侧栏版本号前的 tag 图标：Lucide Tag、排在文字之前、对读屏隐藏', () => {
  // 别名导入：面板里同时有 `el-tag` 组件与一排 `*.tag` 类名（AGENTS.md §图标）。
  assert.match(sidebar, /import \{[^}]*Tag as TagIcon[^}]*\} from '@lucide\/vue';/);

  const { descriptor } = parse(sidebar);
  const badge = astFindAll(descriptor.template.ast, (node) => astHasClass(node, 'version-badge'))[0];
  assert.ok(badge, '找不到 .version-badge 节点');
  const kids = badge.children.filter((node) => node.type === 1);
  assert.equal(kids.length, 2, '版本号徽标里只有图标与文字两件');
  assert.equal(kids[0].tag, 'TagIcon', 'tag 图标必须排在版本号文字之前');
  assert.equal(kids[1].tag, 'span');
  assert.ok(astHasClass(kids[1], 'version-badge__text'), '版本字符串要包在独立元素里——压缩的是文字，不是把图标挤出去');

  const attr = (name) => (kids[0].props || []).find((p) => p.name === name)?.value?.content;
  const bind = (name) => (kids[0].props || []).find((p) => p.name === 'bind' && p.arg?.content === name)?.exp?.content;
  assert.equal(attr('aria-hidden'), 'true', '装饰性图标要对读屏隐藏');
  assert.equal(bind('size'), '13', '图标 13px：比 12px 的版本字号大一档才不显矮（同侧栏 17 vs 15 的口径）');

  // 祖先条件（`.sidebar.is-collapsed`）会让层叠工具对同名主语答错，所以直接读规则文本。
  const css = stripComments(themeCss);
  const badgeRule = css.match(/\.sidebar__footer \.version-badge \{([^}]*)\}/);
  assert.ok(badgeRule, '找不到 `.sidebar__footer .version-badge` 规则');
  assert.match(badgeRule[1], /display:\s*flex/);
  assert.match(badgeRule[1], /gap:\s*5px/);
  const iconRule = css.match(/\.sidebar__footer \.version-badge__icon \{([^}]*)\}/);
  assert.ok(iconRule, '图标要显式不参与收缩，否则长版本号会把它压扁');
  assert.match(iconRule[1], /flex:\s*0 0 auto/);
  const textRule = css.match(/\.sidebar__footer \.version-badge__text \{([^}]*)\}/);
  assert.ok(textRule, '版本字符串要带省略号兜底');
  for (const decl of ['overflow: hidden', 'text-overflow: ellipsis', 'white-space: nowrap']) {
    assert.ok(textRule[1].includes(decl), `版本字符串缺 ${decl}`);
  }
});

test('收起开关在底部控件行，排在刷新之前；品牌行不再有按钮', () => {
  // 2026-10-07 用户要求：收起开关从品牌行右端移到底部（覆盖设计稿——稿子的
  // `.sidebar-footer` 只有标签/版本/刷新/主题四个元素，`.sidebar-toggle` 画在
  // `.brand` 右端）。判据钉的是**位置与顺序**这两件事实。
  const collapseAt = sidebar.indexOf(':aria-expanded="!effectiveCollapsed"');
  const refreshAt = sidebar.indexOf('检查应用更新');
  const footerAt = sidebar.indexOf('class="sidebar__footer"');
  assert.ok(collapseAt > 0, '应有收起开关');
  assert.ok(collapseAt > footerAt, '收起开关必须落在 .sidebar__footer 之后');
  assert.ok(collapseAt < refreshAt, '收起开关排在刷新之前（控件组的第一个）');
  // 品牌行只剩 logo 与文字：`.brand__toggle` 连同它的绝对定位规则一起没了。
  // 判据不许被注释里的解释文字命中（那里正是在说明「为什么删」），所以模板段
  // 看有没有按钮、样式段先剥注释再看还有没有那条规则。
  const brandBlock = sidebar.slice(
    sidebar.indexOf('class="brand"'),
    sidebar.indexOf('class="sidebar__nav"'),
  );
  assert.doesNotMatch(brandBlock, /<button/, '品牌行不该再有按钮');
  assert.doesNotMatch(stripComments(scopedStyle(sidebar)), /brand__toggle/, '`.brand__toggle` 的规则已删');
  assert.doesNotMatch(themeCss, /\.brand\s*\{[^}]*position:\s*relative/, '只为绝对定位开关存在的定位要跟着删');
});

test('收起态底部竖排三个控件（64px 侧栏横排必然溢出到主区）', () => {
  // 后代 + 类组合选择器，层叠工具按主语匹配时只看到 `.sidebar__footer`，
  // 问不出 `is-collapsed` 那一半，所以这条直接看选择器文本。竖排落在控件组
  // 上（`.sidebar__footer-actions`）：footer 本身已经是 column，收起态与展开
  // 态的差别在「控件组是横排还是竖排」。
  assert.match(
    themeCss,
    /\.sidebar\.is-collapsed \.sidebar__footer-actions\s*\{[^}]*flex-direction:\s*column/,
  );
  // 第二行（版本号）整行隐掉：隐整行才不留下一行空高（footer 的 gap 仍会算它）。
  assert.match(themeCss, /\.sidebar\.is-collapsed \.sidebar__footer-meta\s*\{\s*display:\s*none/);
});

test('品牌主名 + 副名：两行固定、副名小一档，且不在单词内部断行', () => {
  // 2026-11-02 用户 Windows 实机报：文字块只有 72px，`--font-serif` 在 Windows
  // 落到 Georgia，长品牌名放不下时原先的 `overflow-wrap: anywhere` 会在**单词
  // 内部**断开。现在主名 14px 起一行、副名是固定第二行的小号子元素——换行由
  // 结构决定，不再赌字体度量。
  //
  // 2026-11-12 用户 Windows 实机报「slogan 压住分割线」：Windows 的手写体落在
  // Segoe Print，同字号比 macOS 的 Bradley Hand 宽约 13%，18px 时右缘会顶到
  // 侧栏右侧那条分割线。Windows 因此覆盖到 16 / 13px（见 theme.css 那条
  // `body.platform-windows`）。
  // 层叠工具不建模祖先条件：Windows 覆盖的特异度更高，`effectiveDeclaration`
  // 只答得到覆盖后的值——**两个平台各钉一头**，基线 18 / 15 从规则文本读。
  const brandNameRule = stripComments(themeCss).match(/\.brand__name \{([^}]*)\}/);
  assert.ok(brandNameRule, '找不到 `.brand__name` 规则');
  assert.match(brandNameRule[1], /font-size:\s*18px/, 'macOS 基线仍是 18px（2026-11-10 用户要求加粗加大）');
  assert.match(brandNameRule[1], /font-weight:\s*700/);
  assert.equal(
    effectiveDeclaration(['brand__name'], RULES, 'font-size'),
    '16px',
    'Windows 覆盖必须落在 .brand__name 上（Segoe Print 更宽，保持与 macOS 同一右缘）',
  );
  assert.equal(
    effectiveDeclaration(['brand__name__sub'], RULES, 'font-size'),
    '13px',
    'Windows 副名跟着缩一档（16 : 13 维持与 18 : 15 相同的两行比例）',
  );
  assert.equal(effectiveDeclaration(['brand__name'], RULES, 'font-weight'), '700');
  assert.equal(effectiveDeclaration(['brand__name'], RULES, 'white-space'), 'nowrap');
  assert.equal(
    effectiveDeclaration(['brand__name'], RULES, 'overflow-wrap'),
    null,
    '主名不许再允许任意断行（`anywhere` 会把 DeepSeek 拆成 DeepSee / k）'
  );
  const subRule = stripComments(themeCss).match(/\.brand__name__sub \{([^}]*)\}/);
  assert.ok(subRule, '找不到 `.brand__name__sub` 规则');
  assert.match(subRule[1], /font-size:\s*15px/, '「Studio」比主名小一档（macOS 基线 15px）');
  assert.equal(
    effectiveDeclaration(['brand__name__sub'], RULES, 'font-weight'),
    '700',
    '「Studio」要跟着主名一起加粗（2026-11-10 用户要求）',
  );
  assert.equal(
    effectiveDeclaration(['brand__name__sub'], RULES, 'display'),
    'block',
    '「Studio」必须固定独占第二行，不能靠宽度自然折行'
  );
  assert.equal(
    effectiveDeclaration(['brand__name'], RULES, 'text-overflow'),
    null,
    '主名不许再声明 text-overflow（2026-10-25 用户要求完全显示，省略号方案已被否掉）'
  );

  // 模板：主名「Dsh-Xlink」+ 副名「Studio」（2026-11-08 用户要求的 slogan）。
  const brandName = templateOf(sidebar).match(/<div class="brand__name">([\s\S]*?)<\/div>/);
  assert.ok(brandName, '找不到 .brand__name 节点');
  assert.match(brandName[1], /^\s*Dsh-Xlink\s*<span class="brand__name__sub">Studio<\/span>\s*$/);
});

test('鲸鱼图标放大到 42px，且 `<img>` 的尺寸属性与 CSS 相等', () => {
  // 2026-10-08 用户截图指过来：「黑鲸icon放大」。34px 与 15px 主名 + 11px 副名
  // 那一摞文字等高，读起来是「配图」而不是品牌主体。
  assert.equal(effectiveDeclaration(['brand', 'img'], RULES, 'width'), '42px');
  assert.equal(effectiveDeclaration(['brand', 'img'], RULES, 'height'), '42px');
  // `flex: 0 0 <同值>` 少一条，图标就在 flex 行里被文字挤扁——图会变形而不报错。
  assert.match(stripComments(themeCss), /\.brand img\s*\{[^}]*flex:\s*0 0 42px/);

  // **属性与 CSS 必须相等**：CSS 只覆盖绘制，`width` / `height` 属性是给读屏与
  // 布局的第一手尺寸，两处各写一遍的话迟早漂——漂了之后无障碍文本念出的尺寸
  // 与眼睛看到的不一样，而没有任何检查会响。
  const attr = /<img src="\/whale-icon\.png" alt="" width="(\d+)" height="(\d+)"/.exec(sidebar);
  assert.ok(attr, 'SideBar 的鲸鱼图标应带 width / height 属性');
  assert.equal(attr[1], '42', '`<img width>` 与 theme.css 的 `.brand img` 不一致');
  assert.equal(attr[2], '42', '`<img height>` 与 theme.css 的 `.brand img` 不一致');
  // 收起态 64px 侧栏减去 8px 横向内边距后内容盒 48px，图标放得下吗？
  assert.ok(42 <= 64 - 16, '图标在收起态的侧栏内容盒里放不下（图标会比侧栏还宽）');
});

/** `:root` 里某个档位 token 的字面值（排版 / 控件档位只定义一次，两套主题共用）。 */
function tokenValue(name) {
  const m = new RegExp(`(?:^|[;{\\s])${name}:\\s*([^;]+);`).exec(stripComments(themeCss));
  assert.ok(m, `theme.css 的 :root 里缺 ${name}`);
  return m[1].trim();
}

/**
 * 两个 #rrggbb 的 WCAG 对比度。只吃字面十六进制——判据要算的是**画出来的那两个像素**
 * 的比值，所以调用方必须先把 token 解析成值；传进来一个 `var(--x)` 会算成 NaN 而
 * 不是报错，那种情况下断言会以「值不对」的措辞报出 NaN，排查方向会被带偏。
 */
function contrastRatio(a, b) {
  const channel = (c) => {
    const v = c / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  };
  const luminance = (hex) => {
    assert.match(hex, /^#[0-9a-f]{6}$/i, `contrastRatio 只接受 6 位十六进制，收到 ${hex}`);
    const n = parseInt(hex.slice(1), 16);
    return (
      0.2126 * channel((n >> 16) & 255) +
      0.7152 * channel((n >> 8) & 255) +
      0.0722 * channel(n & 255)
    );
  };
  const [x, y] = [luminance(a), luminance(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

test('概览卡头的主操作放大到 30px / 13.5px，图标槽跟着抬', () => {
  // Element Plus 的 `size="small"` 是 24px / 12px —— 与 17px 的块标题、20px 的
  // 版本号并排时读起来像脚注，而这两枚恰恰是那一屏唯一的**主操作**。
  // 2026-10-08 起这份规格按**角色**收进 theme.css 的 `.btn-action`，写在任何
  // 一个面板的 scoped 块里都只有那一页是这一档。
  const css = stripComments(themeCss);
  const size = /\.btn-action\s*\{([^}]*)\}/.exec(css);
  assert.ok(size, '应有共用的动作按钮规格 .btn-action');
  assert.match(size[1], /height:\s*var\(--action-h\)/);
  assert.match(size[1], /font-size:\s*var\(--fs-action\)/);
  // 只抬盒高不抬横向内边距，两枚挤在一起像被人按扁了——横向要一起走。
  assert.match(size[1], /padding:\s*0 15px/);
  assert.equal(tokenValue('--action-h'), '30px');
  assert.equal(tokenValue('--fs-action'), 'var(--fs-5)');
  // 图标槽同理。`.entity-action` 那种列表行里的圆形图标按钮**刻意不挂这个类**：
  // 那是「紧凑动作」，另一个角色，由自己的 26px 规则管。
  assert.match(css, /\.btn-action \.el-icon\s*\{\s*font-size:\s*var\(--fs-6\)/);

  // **七枚动作按钮都要挂上这个类**，一处漏挂就退回 EP 自己的尺寸。
  // 判据分两层：① 每个面板挂了几处（数「类」而不是数 `class="…"` 那个整串）；
  // ② 三枚**文案不歧义**的逐个点名。
  // 不按文案去找按钮是因为「工作台」既在按钮正文里、也在 `:title` 与另外两枚
  // 按钮的正文里（「工作台窗口」），`includes` 一数就是四枚——判据会变成掷骰子。
  // 2026-10-28：概览的套餐用量卡迁到「用量分析」页，卡上那两枚动作随之搬家；
  // 「查看详情」入口删除、只留「刷新」。计数按新归属拆开，概览从 5 降到 3。
  // 2026-11-07：概览卡不再按内核整页替换，MiniMax 的六枚动作挂同一个
  // `.btn-action` 角色类（清理旧记录 / 重试停止 / 工作台·启停 = 2 个状态分支 /
  // 安装内核），3 → 8。
  const expected = {
    'shell/OverviewPanel.vue': 5, // 官网网页版 1 + MiniMax 异常恢复/安装 3（常规启停已并入内核胶囊）+ 更新并重启 1
    'subscription/SubscriptionUsageCard.vue': 1, // 刷新
    'skills/SkillsPanel.vue': 2, // 浏览 topic / 安装
    'plugins/PluginsPanel.vue': 1, // 手动安装
  };
  for (const [rel, n] of Object.entries(expected)) {
    const tpl = templateOf(readFileSync(resolve(SRC, rel), 'utf8'));
    assert.equal(
      (tpl.match(/\bbtn-action\b/g) || []).length,
      n,
      `${rel} 应当恰好有 ${n} 处 btn-action（多出来的是漏收的新按钮，少了的是被摘掉的）`,
    );
  }
  // 点名三枚：按**它们独有的 `@click` 绑定**找开标签，而不是按可见文案。
  // 文案会重名（「工作台」还在 `:title` 与另外两枚按钮的正文里），而 `@click`
  // 的值在这个面板里只出现一次，落到哪一枚没有歧义。
  for (const [rel, click] of [
    ['plugins/PluginsPanel.vue', '@click="installFromSpec"'],
    ['skills/SkillsPanel.vue', "aria-label=\"打开 GitHub dsh-skill topic\""],
    ['skills/SkillsPanel.vue', '@click="installSkill"'],
    ['shell/OverviewPanel.vue', '@click="discardMcodeRunRecord"'],
  ]) {
    const tpl = templateOf(readFileSync(resolve(SRC, rel), 'utf8'));
    const at = tpl.indexOf(click);
    assert.ok(at > 0, `${rel} 里找不到 ${click}`);
    const open = tpl.lastIndexOf('<el-button', at);
    const tag = tpl.slice(open, tpl.indexOf('>', open) + 1);
    assert.match(tag, /\bbtn-action\b/, `${rel} 里 ${click} 那枚按钮没挂 btn-action`);
  }
  // 「工作台」那两枚带 `:class` 绑定，静态 class 与它并存是 Vue 的正常用法——
  // 顺带钉住，免得有人以为两者互斥而删掉静态那个。
  assert.match(overview, /class="btn-action"\s*\n\s*:class="\{/);

  // **不许有面板自己再写一份盒高**——那正是「各挑一个」的复发口。
  const scopedBlocks = [...readdirSync(SRC, { recursive: true, withFileTypes: true })]
    .filter((e) => e.isFile() && e.name.endsWith('.vue'))
    .map((e) => [e.name, readFileSync(resolve(SRC, e.parentPath ?? e.path, e.name), 'utf8')]);
  const withLocalHeight = scopedBlocks
    .filter(([, t]) => t.includes('.btn-action') && /btn-action[^}]*height/.test(t))
    .map(([n]) => n);
  assert.deepEqual(withLocalHeight, [], '不该有面板在 scoped 块里另写 btn-action 的盒高');
});

test('技能页的两种标题都在档位上，且输入行与同行按钮等高', () => {
  // 「社区资源」原先是 `<span class="card-title">`，而 `.card-title` 在本仓**没有
  // 对应规则**（设计稿里有、实现里从来没接），字号直接继承 body 的 14px——同一张
  // 卡里比「技能社区」还小。改成 `<h2>` 后 `.card h2` 那一份自动生效。
  const tpl = templateOf(skills);
  assert.match(tpl, cardTitle('社区资源'), '「社区资源」应是 <h2>，让 `.card h2` 生效');
  assert.doesNotMatch(tpl, /class="card-title"/, '`.card-title` 没有对应规则，别再用它当卡头标题');
  // 卡内小节标题（技能社区 / 手动安装）与 `.card h3` 同档。
  assert.equal(
    effectiveDeclaration(['community-title'], RULES, 'font-size'),
    'var(--fs-subtitle)',
  );
  // 输入框必须跟着按钮一起压：只压按钮的话按钮比输入框矮 2px，一高一矮看着像没对齐。
  assert.match(
    stripComments(themeCss),
    /\.install-row \{[^}]*--el-component-size:\s*30px/,
    '.install-row 应把输入框压到与动作按钮同一档',
  );
});

// --- 系统健康 -------------------------------------------------------------
//
// 设计稿 `card-caption health-ok">全部正常`。汇总句只数异常格（bad / warn）：
// 「尚未读取」「暂无」是中性态，算进异常会让一张健康的卡写出「1 项异常」。

test('系统健康卡头有一句汇总，且异常态翻红', () => {
  assert.match(controlTower, /healthCaption/);
  // 异常判定落在 `cell()` 里而不是 caption 自己：caption 与下方四行必须同源
  // （分开遍历两份数据一旦不同步，汇总句就会和实际行对不上）。
  assert.match(controlTower, /bad:\s*tone === 'bad' \|\| tone === 'warn'/);
  assert.equal(effectiveDeclaration(['diag-card__aside', 'diag-card__aside--bad'], RULES, 'color'), 'var(--el-color-danger)');
});

// --- 内核版本页 -----------------------------------------------------------
//
// 设计说明 §2：卡片标题是「**官方版本**」，标题 + 最近检查时间 + 两个图标操作
// 必须同一行且标题不换行（换行会遮住 tooltip）。

test('发布列表卡头叫「官方版本」而不是「npm 发布」，标题不换行', () => {
  assert.match(versionsPanel, /<span class="official-version-title">官方版本<\/span>/);
  assert.doesNotMatch(versionsPanel, />npm 发布</);
  assert.equal(effectiveDeclaration(['list-head-with-logo'], RULES, 'flex-wrap'), 'nowrap');
  assert.equal(effectiveDeclaration(['official-version-title'], RULES, 'white-space'), 'nowrap');
});

test('npm 标志与「最近检查」是 12px 小字、住在动作组里靠右（不占标题右侧）', () => {
  // 2026-10-10 用户两次拍板，逐步收窄：标志与时间戳原先排在标题右侧、字号与标题
  // 同档，这一行读起来像标题本身有三个组成部分（官方版本 / npm / 最近检查 3 分钟前），
  // 而真正可点的两个动作被挤到最边上。第二次要「小字 + 靠右 + 紧贴按钮」，
  // 第三次再「小一号」——13px 在这一行仍偏重，它是三者里唯一的文字，
  // 字号压过按钮就又读成「一句话 + 两个图标」而不是一组紧凑的注脚。
  //
  // **判据钉的是「它们在 `.release-list-actions` 之内」这一个形状**，不是各自
  // 的样式：位置关系一旦退回去（标志又回到标题与动作组之间），这一条立刻红，
  // 而只断言字号的话，把标志挪回左边同样 12px 照样绿、症状一模一样。
  const tpl = templateOf(versionsPanel);
  const head = tpl.slice(tpl.indexOf('class="list-head-with-logo"'));
  const actionsAt = head.indexOf('class="release-list-actions"');
  const logoAt = head.indexOf('class="brand-logo"');
  const captionAt = head.indexOf('class="card-caption"');
  assert.ok(actionsAt >= 0, '卡头必须有动作组');
  assert.ok(logoAt > actionsAt, 'npm 标志必须落在动作组**之内**（它在动作组起点之后）');
  assert.ok(captionAt > actionsAt, '「最近检查」必须落在动作组**之内**');
  // 两枚 icon-only 按钮在动作组里，标志与时间戳排在它们**之前**——它们是注脚，
  // 可点的动作才是这一行右侧的重心。
  const firstBtn = head.indexOf('aria-label="检查官方版本"');
  assert.ok(logoAt < firstBtn, '标志排在两个动作之前');
  assert.ok(captionAt < firstBtn, '时间戳排在两个动作之前');

  // 字号：**12px 一档**（2026-10-10 用户第三次拍板「再小一号」）。13px（`--fs-desc`）
  // 在这一行仍然偏重——它是三者里唯一的文字，字号一压过按钮，
  // 「标志 + 时间 + 两个动作」就读成「一句话 + 两个图标」而不是一组紧凑的注脚。
  // 12px 与 12px 的标志同档，视觉重量才对得上。
  // **必须真的查出值**：只断「有这条声明」的话，写成 14px 照样绿，而那正是
  // 用户两次否掉的中间态。
  assert.equal(effectiveDeclaration(['list-head-with-logo', 'brand-logo'], RULES, 'width'), '12px');
  assert.equal(
    effectiveDeclaration(['list-head-with-logo', 'card-caption'], RULES, 'font-size'),
    'var(--fs-5)',
    '「最近检查」要与标志同档（12px），不是标题同档也不是 13px 那档',
  );

  // 紧凑：标志与时间戳之间、时间戳与按钮之间，各有一段固定间距，三者读成一组。
  // **不许靠 `.release-list-actions` 的 gap 实现**——那个 2px 是为两个贴邻的
  // icon-only 按钮之间的关系定的，改动它会把那两个动作也撑开。
  assert.equal(
    effectiveDeclaration(['list-head-with-logo', 'brand-logo'], RULES, 'margin-right'),
    '6px',
    '标志与时间戳之间要留一段间距，否则两者糊在一起',
  );
  assert.equal(
    effectiveDeclaration(['list-head-with-logo', 'card-caption'], RULES, 'margin-right'),
    '6px',
    '时间戳与两个按钮之间要留一段间距，否则注脚压着动作',
  );
});

test('两个动作收成 icon-only（带 aria-label），卡头给出最近检查时间', () => {
  assert.match(versionsPanel, /aria-label="检查官方版本"/);
  assert.match(versionsPanel, /aria-label="打开发布页"/);
  assert.match(versionsPanel, /\{\{ checkedLabel \}\}/, '卡头应渲染 checkedLabel');
  // 没成功检查过一次时整句不渲染，而不是写「尚未检查」——下面那句空态已经说了。
  assert.match(versionsPanel, /const checkedLabel = computed\(\(\) => \{[\s\S]*?return age \? `最近检查 \$\{age\}` : '';/);
});

test('空发布列表不参与「吃掉剩余高度」，已安装空态垂直居中', () => {
  assert.match(versionsPanel, /release-list-box:has\(> \.release-list > \.muted:only-child\)/);
  assert.match(versionsPanel, /installed-list:has\(> \.el-empty\)/);
  assert.equal(
    effectiveDeclaration(['installed-list', 'el-empty'], RULES, 'justify-content'),
    'safe center',
    '空间不足时，空态应从可滚动区域的顶部开始',
  );
});

// --- 列表空态换行 ---------------------------------------------------------
//
// Element Plus 的 `.el-empty__description p` 不换行，而 `.entity-list` 有
// `overflow: hidden`：两列布局下左栏约 360px，26 字的说明被裁掉后半句，
// 看着像「插件」两个字后面渲染坏了。

test('列表空态描述允许换行且限宽在容器内（插件页 / 技能页共用这一条）', () => {
  const tokens = ['entity-list', 'is-empty', 'el-empty__description', 'p'];
  assert.equal(effectiveDeclaration(tokens, RULES, 'white-space'), 'normal');
  assert.equal(effectiveDeclaration(tokens, RULES, 'max-width'), '100%');
  assert.equal(effectiveDeclaration(tokens, RULES, 'margin'), '0 auto');
  // 内边距：0 的话文字贴着虚线框边。
  assert.equal(effectiveDeclaration(['entity-list', 'is-empty', 'el-empty'], RULES, 'padding'), '22px 14px');
});

// --- 功能齐备（入口不减少）-------------------------------------------------
//
// 用户 2026-10-07 明确「原本的功能不能丢失，要保证功能齐备」。对齐设计稿时
// 唯一一次删入口是概览页的「查看日志」按钮——它与「系统健康 → 日志系统」
// 指向同一件事，行为还不一致（前者直接开独立窗口，后者走弹层）。
// 设计说明 §4 对独立窗口的要求是「日志查看 | LogModal.vue | 保留刷新、折叠
// 侧栏和独立日志窗口入口」，这三项都在弹层里，所以入口没丢。这条判据钉的
// 就是那三项——有人日后把它们删了，这里会红。

// 设计说明 §独立窗口把十一个窗口 / 弹窗逐个列了出来，逐一标了「开发要求」。
// 它们不像概览页的卡片那样显眼：删掉一个入口往往只表现为「某个菜单项不见了」，
// 而那一行通常还有别的入口接着，肉眼扫不出来。这条判据把「文件在 + 还有调用方」
// 一起钉住——只在文件树上存在、没有任何地方挂载的弹窗，和不存在是一回事。
const WINDOW_ENTRY_POINTS = [
  ['ui/src/usage/UsageWindow.vue', '模型用量'],
  ['ui/src/subscription/SubscriptionWindow.vue', '套餐用量'],
  ['ui/src/official-chat/OfficialChatTabs.vue', '官网对话'],
  ['ui/src/logs/LogModal.vue', '日志查看'],
  ['ui/src/shell/ProgressOverlay.vue', '长任务进度'],
  ['ui/src/plugins/PrecheckDialog.vue', '插件预检'],
  ['ui/src/incidents/IncidentModal.vue', '启动故障'],
  ['ui/src/diagnostics/DiagnosisShell.vue', '诊断页面'],
  ['ui/src/diagnostics/SnapshotRestoreDialog.vue', '环境回退确认'],
  ['ui/src/diagnostics/SnapshotCard.vue', '环境回退入口'],
];

test('设计说明 §独立窗口 列出的十个窗口 / 弹窗都在，且都还有入口', () => {
  for (const [rel, label] of WINDOW_ENTRY_POINTS) {
    // rel 是**相对仓库根**的路径（判据表照抄说明文档里的写法），不要再拼 SRC。
    assert.ok(existsSync(resolve(rel)), `${label}：缺 ${rel}`);
    const name = rel.split('/').pop().replace('.vue', '');
    const ownDir = resolve(rel, '..');
    const refs = [];
    for (const file of [...srcScriptFiles(), ...cssFiles()]) {
      // **同目录的不算引用**。组件自家的 store 模块（`usage/usage.js` 引用
      // `UsageWindow`）只是它自己的状态容器，不是入口——第一版判据没排除它，
      // 结果把 main.js 里的挂载点整段摘掉它照样绿（反向验时才发现）。
      // 入口必须来自这个组件**所在目录之外**：main.js / App.vue / 某个面板。
      if (resolve(file, '..') === ownDir) continue;
      if (readFileSync(file, 'utf8').includes(name)) refs.push(file);
    }
    assert.ok(refs.length > 0, `${label}（${name}）在自身目录之外没有任何地方挂载它，等于没有入口`);
  }
});

test('日志弹层保留刷新、折叠侧栏与独立窗口入口（设计说明 §4 的硬要求）', () => {
  const modal = readFileSync('ui/src/logs/LogModal.vue', 'utf8');
  // 独立窗口入口。
  // 必须是**调用**（`openLogWindow(...)`）而不是裸引用 `openLogWindow`：函数
  // 搬去共享层之后带了 `name` 形参，裸引用会把 MouseEvent 当文件名发出去，
  // 而 `[object PointerEvent]` 不含路径分隔符、能过 validate_log_name，于是
  // 窗口标题会真的变成「日志 · [object PointerEvent]」。clickHandlerArity 独立
  // 守这条，这里只是顺带要求写成调用，不单独重复一份断言。
  assert.match(modal, /@click="openLogWindow\(/, '弹层要有独立日志窗口入口（必须是调用）');
  // 命令调用搬到了共享层（logs.js），弹层只调用它。钉住「只有一份实现」：
  // 两个入口各写一份 invoke，迟早一个改了另一个没改，于是又回到「同一屏两个
  // 日志入口、点开结果不一致」——那正是 2026-10-07 已经被用户点掉一次的状态。
  assert.match(
    modal,
    /import\s*\{[^}]*\bopenLogWindow\b[^}]*\}\s*from\s*'\.\/logs\.js'/,
    '弹层必须从 logs.js 引入 openLogWindow，而不是自己实现一份'
  );
  assert.doesNotMatch(
    modal,
    /open_log_window/,
    '开窗命令只在 logs.js 发一次；弹层里再写一份就是两个入口两种行为'
  );
  assert.match(
    readFileSync('ui/src/logs/logs.js', 'utf8'),
    /invoke\('open_log_window'/,
    '独立窗口应走后端命令'
  );
  // 刷新
  assert.match(modal, /@click="loadActiveLog"/, '弹层要有重新读取');
  // 折叠侧栏
  assert.match(modal, /LogSidebar/, '分类侧栏仍在');
  assert.match(modal, /collapsed|collapsedManual|sidebarCollapsed/, '侧栏仍可手动收起');
});

test('概览页不再有第二个日志入口（同一屏两个日志入口且行为不一致）', () => {
  // 这条钉的是「不要把它加回来」，理由写在 OverviewPanel 那段模板注释里。
  assert.doesNotMatch(overview, /@click="showLogs/);
  // 而系统健康那一行仍然在：它才是概览页的日志入口。
  assert.match(controlTower, /showLogs\(\)/);
});

// --- 控制塔落位 -----------------------------------------------------------
//
// 2026-10-07 用户改过一次：末行是「需要关注 | 最近操作」**左右并排**，
// 「需要关注」不再独占首行整宽。首行让给「当前内核 / 系统健康」——那两张
// 才是进概览最常看的。

// **末行左右对调过一次**（2026-10-08）：「最近操作」挪到左半栏、「需要关注」到
// 右半栏。起因是「没有待处理项」这个最常见的状态下「需要关注」整张卡不渲染，
// 于是它原本所在的左半栏整块空着——换过来之后异常状态下留白在右，正常状态下
// 是「最近操作（左） | 需要关注（右）」。下面钉的是**对调之后**的落位。
test('控制塔三张塔卡用 order 落位；健康卡在右半栏，最近操作在左、需要关注在右', () => {
  for (const [cls, order, col] of [
    ['diag-card--health', '2', '2'],
    ['diag-card--attention', '5', '2'],
  ]) {
    assert.equal(effectiveDeclaration([cls], RULES, 'order'), order, `${cls} 的 order`);
    assert.equal(effectiveDeclaration([cls], RULES, 'grid-column'), col, `${cls} 的 grid-column`);
  }
  // 「最近操作」的基线落位**按规则文本判**，不走 effectiveDeclaration：2026-10-10
  // 起它多了一条 `.overview-grid:not(:has(.diag-card--attention)) …{1 / -1}`
  // ——那条规则的「能不能命中」取决于 DOM（有没有那张卡），而层叠工具只认主语，
  // 于是它会拿条件规则当基线回答（`'1 / -1' !== '1'`）。两条都得钉住。
  const activityBlocks = ruleBlocks(stripComments(diagnosticsCss));
  const activityBase = activityBlocks.find((r) => r.selector === '.diag-card--activity');
  assert.ok(activityBase, '必须有 .diag-card--activity 这条基线规则');
  assert.match(activityBase.body, /order:\s*4/, '最近操作的 order');
  assert.match(activityBase.body, /grid-column:\s*1\s*;/, '最近操作默认占左半栏');
  const activityFull = activityBlocks.find((r) =>
    r.selector === '.overview-grid:not(:has(.diag-card--attention)) .diag-card--activity'
  );
  assert.ok(activityFull, '缺少「没有需要关注时最近操作横跨整行」那条规则');
  assert.match(activityFull.body, /grid-column:\s*1\s*\/\s*-1/);
  // 「需要关注」缺席时行号会整体前移，所以三条都得是 order 而不是 grid-row。
  for (const cls of ['diag-card--health', 'diag-card--attention', 'diag-card--activity']) {
    assert.equal(effectiveDeclaration([cls], RULES, 'grid-row'), null, `${cls} 不该用 grid-row 落位`);
  }
  assert.ok(diagnosticsCss.includes('.diag-rows--grid'), '健康行列表应在 grid 里');
});

test('概览主栅格：末行吃满剩余纵向空间（2026-10-31 起三行）', () => {
  // 2026-10-08 用户要求「两个功能块都增加高度，用满纵向高度」。此前是
  // `align-content: start` 且不写行高，末行两张卡有多高就多高，内容少的时候
  // 下半屏空一大片。
  // 2026-10-28：套餐用量卡迁出后第 3 行消失，行模板从三行收成两行；
  // 2026-10-31「今日模型用量」整宽卡插成第二行，行模板回到三行；「吃满剩余
  // 高度」的落点仍是末行（最近操作 | 需要关注）。
  assert.equal(
    effectiveDeclaration(['overview-grid'], RULES, 'grid-template-rows'),
    'auto auto minmax(min-content, 1fr)',
    '末行必须是 min-content 起底、1fr 吃剩余——写成 minmax(0, 1fr) 会在空间不够时'
      + '把卡压扁、内容溢出自己的格子，看着像布局坏了'
  );
  assert.equal(effectiveDeclaration(['overview-grid'], RULES, 'flex'), '1');
  // 百分比高度要解得开，祖先 `.panel` 必须是确定高度那一层。
  assert.equal(effectiveDeclaration(['panel'], RULES, 'min-height'), '100%');
});

test('行尾动作是带边框、带 icon 的 badge，不是纯文字箭头', () => {
  // 2026-10-08 用户要求「操作按钮高亮、加 icon、badge 边框」。此前那格是一段
  // 纯文字（› / 查看），在一列不能点的读数里完全看不出能不能点。
  const css = readFileSync('ui/src/diagnostics/diagnostics.css', 'utf8');
  const cta = css.match(/\.diag-row__cta \{([^}]*)\}/);
  assert.ok(cta, '必须能找到 .diag-row__cta 规则');
  assert.match(cta[1], /border:\s*1px solid var\(--accent-line\)/, 'badge 必须有边框');
  assert.match(cta[1], /background:\s*var\(--accent-fill\)/, 'badge 必须有填色（高亮）');
  assert.match(cta[1], /border-radius:\s*999px/, 'badge 形态是胶囊');
  // 展开箭头**不该**复用这个类：它标的是「还有没有」，不是动作。
  assert.match(css, /\.diag-row__caret \{/, '展开箭头要有独立的类名');
  assert.doesNotMatch(
    css,
    /\.diag-row__arrow/,
    '动作与展开指示不能共用一个类名：改其中一种会顺手改到另一种'
  );
  // 三处行尾动作都要渲染成 badge，且都带 icon。
  const tower = readFileSync('ui/src/diagnostics/ControlTower.vue', 'utf8');
  // 三张塔卡的行尾动作各一枚：需要关注「处理」、系统健康的提示、最近操作「查看」。
  const badges = (tower.match(/class="diag-row__cta"/g) || []).length;
  assert.equal(badges, 3);
  // **三枚都必须带 icon**：只断言「有一枚带」的话，删掉另外两枚照样绿——
  // 而删掉图标正是最容易发生的那种改动（换个 icon 名、或复制粘贴时漏掉）。
  const icons = (tower.match(/<el-icon aria-hidden="true"><ArrowRight \/><\/el-icon>/g) || []).length;
  assert.equal(icons, badges, '每一枚 badge 都要带 icon，不能只给一枚');
  // import 那行现在是三个图标：`ArrowRight` 是行尾动作的箭头，另外两个是
  // 卡片标题的蓝底方块（系统健康 / 最近操作，设计稿 2026-10-10）。判据只钉
  // **`ArrowRight` 仍在这份 import 里**——写成整行相等的话，每加一个标题图标
  // 都要动这条断言，而它守的是「箭头图标没有因为改名而消失」。
  assert.match(tower, /import \{[^}]*\bArrowRight\b[^}]*\} from '@element-plus\/icons-vue'/);
  // 塔卡的两枚标题方块必须真的渲染，且用的就是 import 进来的那两个名字——
  // 只断言方块数量的话，把图标换成任意别的组件照样绿。
  for (const name of ['FirstAidKit', 'Document']) {
    assert.match(tower, new RegExp(`<span class="card-title-icon"[^>]*><el-icon><${name} \\/><\\/el-icon></span>`),
      `塔卡标题方块缺少 ${name}`);
  }
});

test('概览主栅格只剩内核卡一枚显式 order：用量卡落位随卡片迁出删除', () => {
  assert.equal(effectiveDeclaration(['kernel-card'], RULES, 'order'), '1');
  // 2026-10-28：原「套餐用量」卡（order: 3 整宽跨两列）已迁到「用量分析」页。
  // 它的落位声明必须一起删——留着不会命中任何元素，却让人以为概览还在排第三行。
  assert.equal(effectiveDeclaration(['usage-card'], RULES, 'order'), null);
  // 首次运行引导仍是最优先的一张（order: 0，占首行整宽），别在删第三行时顺手带走。
  assert.equal(effectiveDeclaration(['callout-firstrun'], RULES, 'order'), '0');
});

// --- 叠色 token（主题适配）-------------------------------------------------
//
// 2026-10-07 用户要求核对弹窗与副窗的主题适配，根因是全仓 40 处写死的
// `rgba(255,255,255,…)` 与 5 处 `rgba(0,0,0,…)`：暗色下叠白是对的，浅色下
// 「白底上的白 hover」「白底上的白进度条轨道」直接消失。同一个视觉意图必须
// 走同一个变量，两套主题各给值。

const OVERLAY_TOKENS = ['--overlay-faint', '--overlay-soft', '--overlay-strong', '--surface-sunken'];

test('四个叠色 token 在浅色与暗色下都有定义（`:root` 与 `html.dark` 各一份）', () => {
  const css = themeCss;
  // 按**选择器块**切，不按 `indexOf('html.dark')`：文件开头的注释里就提到了
  // `html.dark` 这个字样，第一次出现远早于真正的选择器块，切出来长度是负的。
  const darkStart = css.indexOf('\nhtml.dark {');
  assert.ok(darkStart > 0, 'theme.css 里应有 html.dark 选择器块');
  const light = css.slice(0, darkStart);
  const dark = css.slice(darkStart);
  for (const token of OVERLAY_TOKENS) {
    assert.match(light, new RegExp(`${token}:\\s*[^;]+;`), `${token} 缺浅色定义`);
    assert.match(dark, new RegExp(`${token}:\\s*[^;]+;`), `${token} 缺暗色定义`);
    // 「有定义」还不够：批量化替换叠色时**定义行自己**也会被替掉，于是
    // `--overlay-strong: var(--overlay-strong)` 这种自引用照样通过上面那条
    // （它当然「有定义」），而那会让这个变量彻底失效。这里钉住值必须是字面量。
    for (const [label, block] of [['浅色', light], ['暗色', dark]]) {
      const m = new RegExp(`${token}:\\s*([^;]+);`).exec(block);
      assert.doesNotMatch(
        m[1],
        /var\(/,
        `${label}的 ${token} 指向了另一个变量（自引用会让它彻底失效）：${m[1]}`
      );
    }
  }
});

test('生产 CSS / Vue 里不再有硬编码的白叠色（注释不算）', () => {
  // 注释里允许出现字面量：那里正是在解释「为什么这一处当年写死了」。用
  // `stripComments` 剥块注释而不是逐行判断——那段解释写在 `/* */` 中间、
  // 不在行首，逐行方案会漏掉它，判据于是红在自己文件里解释「别写死」的
  // 那句话上。行注释另按行剥。
  const files = [
    'ui/src/theme.css',
    'ui/src/diagnostics/diagnostics.css',
    'ui/src/kernel/VersionsPanel.vue',
    'ui/src/subscription/SubscriptionWindow.vue',
    'ui/src/usage/UsageWindow.vue',
    'ui/src/plugins/PrecheckDialog.vue',
    'ui/src/shell/OverviewPanel.vue',
  ];
  const hardcoded = /rgba\(255,\s*255,\s*255/;
  for (const rel of files) {
    const text = stripComments(readFileSync(rel, 'utf8'))
      .split('\n')
      .map((line) => line.replace(/\/\/.*$/, ''))
      // 叠色 token 的**定义行**本身就该是字面量——它就是这套值的真相源。
      // 判据要拦的是「在规则里又写了一遍」，不是「这里有定义」。
      // （刻蚀那版的 `--etch-*` 已随那套样式一起删掉，名单里不留死条目。）
      //
      // `--surface-loading`（2026-10-09 加）在名单里，但**它与上面三个不同类**，
      // 不要拿「和 --overlay-* 一样」理解：那几个是暗色档的「叠白」，写死浅色
      // 主题里就失真（白底白 hover）；`--surface-loading` 是**内嵌加载遮罩盖住的
      // 表面本身**，浅色档就是白、暗色档是 #2c2b30，两套各给一份、所有用法一律
      // 读 token，所以它压根不存在「写死一色、两边失真」这个风险。它落在豁免
      // 里只是因为浅色那行字面上是 `rgba(255,255,255,…)`——判据扫的是字面量，
      // 拦不住的是语义。这一档「必须是两套字面量、不能是 var() 自引用」的判据
      // 由 `epStyles.test.js` 那两条反向测试负责。
      .filter(
        (line) =>
          !/^\s*--(?:overlay-(?:faint|soft|strong)|surface-sunken|surface-loading):/.test(line)
      )
      .join('\n');
    const hit = hardcoded.exec(text);
    assert.equal(hit, null, `${rel} 仍有硬编码白叠色：${hit && hit[0]}`);
  }
});

test('生产 CSS / Vue 里不再有硬编码的黑叠色容器底（阴影与 sunken token 除外）', () => {
  const files = [
    'ui/src/theme.css',
    'ui/src/diagnostics/diagnostics.css',
    'ui/src/kernel/VersionsPanel.vue',
    'ui/src/usage/UsageWindow.vue',
    'ui/src/subscription/SubscriptionWindow.vue',
  ];
  for (const rel of files) {
    const text = stripComments(readFileSync(rel, 'utf8'))
      .split('\n')
      .map((line) => line.replace(/\/\/.*$/, ''))
      .join('\n');
    // 阴影（box-shadow / --shadow*）与 token 定义本身不算：它们的黑是阴影该有的黑。
    const hit = /background:\s*rgba\(0,\s*0,\s*0/.exec(text);
    assert.equal(hit, null, `${rel} 仍有硬编码黑叠色背景：${hit && hit[0]}`);
  }
});

// --- 插件页标题旁的第三方来源提示 -----------------------------------------
//
// 2026-10-07 用户要求：原先页头下面那条整宽 notice 收成标题旁的 ⚠ 图标。
// 三条判据分别钉「形态」「同一份文案」「键盘够得着」，缺一条这条提示就会
// 悄悄退化成只有鼠标用户看得见的东西。

test('插件页不再有整宽 notice 条，免责提示收成标题旁的警告图标', () => {
  const panel = readFileSync('ui/src/plugins/PluginsPanel.vue', 'utf8');
  assert.doesNotMatch(panel, /panel-notice/, '整宽提示条已删除');
  // 规则本身也不能留在 theme.css 里当死 CSS——上一轮删模板引用时漏了样式
  // 的反向案例，这一条一起钉住。
  assert.doesNotMatch(stripComments(themeCss), /\.panel-notice/);

  // 图标挂在「插件」标题旁：`.page-title-row` 是页头标题与图标的同行容器。
  assert.match(panel, /class="page-title-row"/);
  assert.match(panel, /class="head-tip-icon head-tip-icon--warning"/);
  const rowAt = panel.indexOf('class="page-title-row"');
  const titleAt = panel.indexOf('class="page-title"');
  const iconAt = panel.indexOf('head-tip-icon--warning');
  assert.ok(titleAt > rowAt && iconAt > titleAt, '⚠ 必须与标题同在 `.page-title-row` 内');
});

test('警告图标的 tooltip 与可访问名取同一份文案常量', () => {
  const panel = readFileSync('ui/src/plugins/PluginsPanel.vue', 'utf8');
  // 两处各写一遍字符串，改了一处就会出现「图标说有提示、读屏说没提示」。
  assert.match(panel, /const THIRD_PARTY_NOTICE = '第三方插件由社区提供/);
  assert.match(panel, /:content="THIRD_PARTY_NOTICE"/);
  assert.match(panel, /:aria-label="THIRD_PARTY_NOTICE"/);
  // 文案仍在源码里（不因收成图标而消失）：它现在住在 tooltip 里。
  assert.equal(
    (panel.match(/第三方插件由社区提供，本工具不对其安全性负责，请自行甄别。/g) || []).length,
    1,
    '免责文案在 PluginsPanel 里只应出现一次（常量声明处）',
  );
});

test('警告图标可聚焦，且 focus 态与 hover 同色（hover-only 的信息对键盘用户等于不存在）', () => {
  const panel = readFileSync('ui/src/plugins/PluginsPanel.vue', 'utf8');
  assert.match(panel, /head-tip-icon--warning[\s\S]{0,200}?tabindex="0"/);

  assert.equal(effectiveDeclaration(['head-tip-icon--warning'], RULES, 'color'), 'var(--warning)');
  // 与 ⓘ 分色：两条提示严重程度不同。hover 也不改成强调蓝，否则会被读成可点。
  assert.equal(
    effectiveDeclaration(['head-tip-icon--warning'], RULES, 'color', { pseudo: ':hover' }),
    'var(--el-color-warning-dark-2, var(--warning))',
  );
  assert.equal(
    effectiveDeclaration(['head-tip-icon--warning'], RULES, 'color', { pseudo: ':focus-visible' }),
    'var(--el-color-warning-dark-2, var(--warning))',
  );
});

test('页头标题行是 flex 且居中对齐（⚠ 与标题不各走各的）', () => {
  assert.equal(effectiveDeclaration(['page-title-row'], RULES, 'display'), 'flex');
  assert.equal(effectiveDeclaration(['page-title-row'], RULES, 'align-items'), 'center');
});

/** HTML 空元素：标签语法上不带结束标签，不能压进标签栈（压了栈永远弹不回来）。 */
const VOID_TAGS = new Set(['img', 'br', 'hr', 'input', 'meta', 'link', 'source']);

/**
 * 按标签配对取出 `.page-head` 那个元素**及其内部**，而不是往后一直切到文件尾。
 *
 * 必须按配对切：此前用 `src.slice(src.indexOf('page-head'))` 把整个余下文件
 * 都算进来了，标签栈里混进后面几十个兄弟元素，深度读数毫无意义。
 *
 * 也必须先剥注释：Vue 模板里到处是解释结构的中文注释，而这些注释**会写出字面量
 * 标签名**（「外面还要再包一层 `<div>`」）。剥晚了配对就会数出一个不存在的
 * `<div>`，块永远配不平。
 */
function pageHeadBlock(src) {
  const text = src.replace(/<!--[\s\S]*?-->/g, '');
  const open = /<(div|header)[^>]*class="[^"]*\bpage-head\b[^"]*"[^>]*>/.exec(text);
  assert.ok(open, '找不到 .page-head 元素');
  const tag = open[1];
  const re = new RegExp(`<\\/?${tag}\\b[^>]*>`, 'g');
  re.lastIndex = open.index;
  let depth = 0;
  let m;
  while ((m = re.exec(text))) {
    if (m[0].startsWith('</')) {
      depth -= 1;
      if (depth === 0) return text.slice(open.index, re.lastIndex);
    } else if (!m[0].endsWith('/>')) {
      depth += 1;
    }
  }
  assert.fail(`.page-head 的 <${tag}> 没有配对的结束标签`);
}

/**
 * `.page-head` 块里，`class` 里带 `name` 的元素所处的标签栈深度。
 *
 * 深度就是「它外面套着几层还没闭合的标签」。返回 null = 块里没有这个元素。
 * 这里的问法是**结构**问题而不是样式问题，所以不走 CSS 层叠工具。
 */
function elementDepth(block, name) {
  const re = /<(\/?)([a-zA-Z][\w-]*)((?:"[^"]*"|'[^']*'|[^>"'])*?)(\/?)>/g;
  const stack = [];
  let m;
  while ((m = re.exec(block))) {
    const [, close, tag, attrs = '', selfClose] = m;
    if (!close) {
      const cls = (attrs.match(/class="([^"]*)"/) || [])[1] || '';
      if (cls.split(/\s+/).includes(name)) return stack.length;
      if (!selfClose && !VOID_TAGS.has(tag.toLowerCase())) stack.push(tag);
    } else {
      stack.pop();
    }
  }
  return null;
}

test('页头只留标题与 ⓘ：说明收进可聚焦 tooltip，不再常驻 page-desc', () => {
  // Kami 合同 §3.1：页头默认不再铺一整句说明，解释收进标题旁的 ⓘ；
  // 触发元素必须可聚焦，aria-label 与 tooltip 文案来自同一常量。
  assert.equal(effectiveDeclaration(['page-head'], RULES, 'justify-content'), 'space-between');
  assert.equal(
    effectiveDeclaration(['page-head'], RULES, 'flex-wrap'),
    'wrap',
    '页头必须能换行：space-between 放不下时压扁的是唯一可压缩项',
  );
  for (const rel of [
    'ui/src/shell/OverviewPanel.vue',
    'ui/src/shell/SettingsPanel.vue',
    'ui/src/kernel/VersionsPanel.vue',
    'ui/src/plugins/PluginsPanel.vue',
    'ui/src/skills/SkillsPanel.vue',
    'ui/src/usage/UsageAnalysisPanel.vue',
    'ui/src/memory/MemoryPanel.vue',
  ]) {
    const head = pageHeadBlock(readFileSync(rel, 'utf8'));
    assert.doesNotMatch(head, /class="page-desc"/, `${rel} 的页头还有常驻说明；合同要求收进 ⓘ`);
    assert.ok(elementDepth(head, 'page-title') !== null, `${rel} 的页头缺少 .page-title`);
    assert.ok(elementDepth(head, 'head-tip-icon') !== null, `${rel} 的页头缺少 ⓘ 触发元素`);
    assert.match(
      head,
      /class="head-tip-icon"[^>]*tabindex="0"[^>]*:aria-label=/,
      `${rel} 的 ⓘ 必须可聚焦且带可访问名`,
    );
  }
});
test('页头题头：宋体 31px 标题 + 22px 图标 + 16px ⓘ 同属 .page-head__text', () => {
  // 页头排布钉选择器：模板忘挂 .page-head__text 时样式判据照样绿、实机退回块级。
  assert.equal(effectiveDeclaration(['page-head__text'], RULES, 'display'), 'flex');
  assert.equal(effectiveDeclaration(['page-head__text'], RULES, 'align-items'), 'center');
  assert.equal(effectiveDeclaration(['page-title'], RULES, 'flex'), 'none');
  assert.equal(effectiveDeclaration(['page-title'], RULES, 'font-size'), 'var(--fs-page-title)');
  assert.equal(effectiveDeclaration(['page-title'], RULES, 'font-weight'), '600');
  assert.equal(effectiveDeclaration(['page-title'], RULES, 'line-height'), '1');
  assert.equal(effectiveDeclaration(['page-head'], RULES, 'min-height'), '48px', '页头 min-height 48');
  assert.equal(effectiveDeclaration(['page-head__icon'], RULES, 'font-size'), 'var(--size-page-icon)');
  assert.equal(effectiveDeclaration(['head-tip-icon'], RULES, 'font-size'), 'var(--fs-tip-icon)');
  const pageTitleBase = stripComments(themeCss).match(/\.page-title \{([^}]*)\}/);
  assert.ok(pageTitleBase, '找不到 .page-title 基线规则');
  assert.match(pageTitleBase[1], /font-size:\s*var\(--fs-page-title\)/, '基线读共享档位');
  assert.match(pageTitleBase[1], /font-family:\s*var\(--font-serif\)/, '两套主题都用宋体');
  assert.match(themeCss, /--fs-page-title:\s*var\(--fs-11\)/, '--fs-page-title 在 :root 定义');
  assert.match(themeCss, /--size-page-icon:\s*22px/, '页头图标 22px');

  for (const rel of [
    'ui/src/shell/OverviewPanel.vue',
    'ui/src/shell/SettingsPanel.vue',
    'ui/src/kernel/VersionsPanel.vue',
    'ui/src/plugins/PluginsPanel.vue',
    'ui/src/skills/SkillsPanel.vue',
    'ui/src/usage/UsageAnalysisPanel.vue',
    'ui/src/memory/MemoryPanel.vue',
  ]) {
    assert.match(
      pageHeadBlock(readFileSync(rel, 'utf8')),
      /class="page-head__text"/,
      `${rel} 的页头缺少 .page-head__text`,
    );
  }
});
test('tooltip 浮层必须限宽并换行，选择器钉在 [role=tooltip] 而不是 .el-popper', () => {
  // 2026-10-10 用户报「注意宽度控制，做好换行显示，不要出现超长 tooltip」。
  // 根因：EP 的 `.el-popper` 只有 `min-width: 10px`，**没有任何 max-width**，而
  // 浮层是 `position: absolute` 的自适应宽盒子——里面的纯文本有多长浮层就有多宽。
  // 本仓最长的 `SubscriptionWindow` 的 `CAPABILITY_TIP` 约 140 字 ≈ 1680px，
  // 窗口只有 1040px，于是它拉出一整条横穿屏幕、还被窗口裁掉两头的黑条。
  //
  // 为什么是 `[role='tooltip']`：`.el-popper` 是**所有**浮层的公共类，本仓还有
  // 2 个 `el-select` 与 3 个 `el-dropdown` 走同一个类，给它加宽度上限会顺带改掉
  // 下拉菜单的宽度——而菜单本来就该按内容取宽。
  const tip = ruleBlocks(themeCss).filter(
    (r) => /\.el-popper\[role=('|")tooltip\1\]/.test(r.selector),
  );
  assert.equal(tip.length, 1, 'theme.css 里应有且只有一条 .el-popper[role=tooltip] 规则');
  // 2026-11-19 用户截图：select 下拉背板只有 420px，选项内容按 select 宽度渲染后跑到
  // 背板外、叠在弹窗上。原因是 EP 2.14 把 listbox role 放在下拉内层 <ul>，浮层本体
  // 仍是 role=tooltip，被这条限宽一起命中。排除类必须留着。
  assert.match(tip[0].selector, /:not\(\.el-select__popper\)/, 'select 下拉浮层必须排除，否则背板比选项内容窄');

  // 四条声明各有用处，少一条就有一类内容重新撑开：
  //  - min-width: 0        只给上限的话仍能塌到 EP 的 10px
  //  - max-width           真正限住的是「整段纯文本不换行」
  //  - white-space: normal 显式声明，别依赖库的默认值
  //  - overflow-wrap: anywhere  `break-word` 不参与 min-content 计算，在自适应宽
  //    盒子里压不回上限内；本仓 `installTip` 里的路径与 `quarantineNote(row)` 里
  //    的第三方隔离原因**可能全是 ASCII**，中文能自然断行而它们不能。
  for (const [prop, value] of [
    ['min-width', '0'],
    ['max-width', 'min(420px, calc(100vw - 32px))'],
    ['white-space', 'normal'],
    ['overflow-wrap', 'anywhere'],
  ]) {
    // 定位「属性名:」后取到下个 ;/} 为止——indexOf + 字面正则，不用 new RegExp(`…`)
    // 拼串：安全扫描会把那个形状误判成命令注入、拦下整份文件的写入（prop 是上面
    // 循环里的字面量，这里没有任何外部输入）。
    const at = tip[0].body.indexOf(`${prop}:`);
    const m = at >= 0 && tip[0].body.slice(at + prop.length).match(/^:\s*([^;}]+)/);
    assert.equal(m && m[1].trim(), value, `.el-popper[role=tooltip] 缺 ${prop}: ${value}`);
  }

  // 反向：裸 `.el-popper` 不许带 max-width。带了就等于把 select / dropdown 一起
  // 限宽，而那条是本条选择器存在的**全部理由**——错了判据也得跟着错。
  for (const r of ruleBlocks(themeCss)) {
    if (!/^\.el-popper$/.test(r.selector.trim())) continue;
    assert.doesNotMatch(r.body, /max-width/, '裸 .el-popper 不许限宽，会连 select / dropdown 一起改掉');
  }
});

test('EP 的浮层 role / popper-class 前提（tooltip 选择器靠它成立，升级会改）', (t) => {
  // `.el-popper[role='tooltip']` 成立**只因为** EP 给浮层的 `role` prop 默认值就是
  // `"tooltip"`，而 `el-dropdown` 显式传 `role: "menu"`。`el-select` 自 EP 2.14 起
  // 不再给浮层传 role（listbox 落在下拉内层 <ul> 上），浮层本体仍是 role=tooltip，
  // 所以 theme.css 那条规则必须再用 `.el-select__popper` 把 select 排除掉。
  // 升级 EP 时这条会先红——那正是要看的：选择器的正确性建立在这个前提上，
  // 前提变了就得重新确认，而不是继续绿着。
  //
  // 依赖布局变了（只有 `lib/` 没有 `es/`）就跳过，**不假装绿**：这条判据此时
  // 「验不了」，而不是「验过了」。
  const ep = 'node_modules/element-plus/es/components';
  const files = {
    popper: `${ep}/popper/src/popper.mjs`,
    select: `${ep}/select/src/select2.mjs`,
    dropdownProps: `${ep}/dropdown/src/dropdown.mjs`,
  };
  for (const f of Object.values(files)) {
    if (!existsSync(f)) {
      t.skip(`element-plus 产物布局变了（${f} 不存在），这条前提判据无法验证`);
      return;
    }
  }
  const select = readFileSync(files.select, 'utf8');
  assert.match(readFileSync(files.popper, 'utf8'), /role:\s*\{[^}]*default:\s*"tooltip"/s);
  assert.match(readFileSync(files.dropdownProps, 'utf8'), /role:\s*\{[^}]*default:\s*"menu"/s);
  // 排除类名取自 ElSelect 给浮层挂的 popper-class；改名了 theme.css 的 :not() 就失效。
  assert.match(select, /"popper-class":\s*\[_ctx\.nsSelect\.e\("popper"\)/);
  // select 浮层本体不许再显式传 role：传了 listbox 的话属性选择器本就不会命中它，
  // theme.css 的 :not(.el-select__popper) 也就不再是唯一排除手段，前提需要重看。
  const tipStart = select.indexOf('createVNode(_component_el_tooltip, {');
  assert.ok(tipStart >= 0, '找不到 select 渲染的 el-tooltip 节点');
  const tipProps = select.slice(tipStart, select.indexOf('}, {', tipStart));
  assert.doesNotMatch(tipProps, /role:/, 'select 浮层又开始显式传 role 了，重看 theme.css 的排除条件');
});

// --- 技能页的卡片划分 -----------------------------------------------------
//
// 2026-10-07 对齐设计稿：原先「手动安装」是「已安装」卡底部的一条虚线分隔，
// 读起来像「装完了顺手在这里补一个」，而它其实是另一件事——包的来源在社区。
// 设计稿（2817-2820 行）是两张卡：已安装 / 社区资源。

const skills = readFileSync('ui/src/skills/SkillsPanel.vue', 'utf8');

const skillsTpl = templateOf(skills);

test('技能页是「已安装 / 社区资源」两张卡，不是一张卡里的分隔线', () => {
  const cards = skillsTpl.match(/class="card [^"]*"/g) || [];
  assert.deepEqual(cards, ['class="card entity-card"', 'class="card community-card"']);
  assert.match(skillsTpl, cardTitle('社区资源'));
  // 「手动安装」不再挂在已安装卡里：它是社区资源卡的第二段。
  assert.ok(
    skillsTpl.indexOf('社区资源') < skillsTpl.indexOf('手动安装'),
    '「手动安装」应在「社区资源」卡里',
  );
  assert.ok(
    skillsTpl.indexOf('class="entity-list"') < skillsTpl.indexOf('class="card community-card"'),
    '已安装列表应在社区资源卡之前',
  );
  // 原先那条分隔线随拆卡一起没了。
  assert.doesNotMatch(skillsTpl, /section-divider/);
  assert.doesNotMatch(stripComments(themeCss), /\.install-hint/, '`.install-hint` 已随拆卡删除');
});

test('社区资源卡不画设计稿那张「技能状态」卡（后端没返回那些数字，硬写就是编数据）', () => {
  // 设计稿第一张卡写着「启用状态 4 / 4」「活动视图 已同步」。前者可由列表推算，
  // 后者没有任何后端字段支撑——设计说明「不能从设计稿推断出的内容」里点名了
  // 「未在后端返回的余额、百分比、更新时间、星标数量或插件数量」。宁可不画。
  // 判据只看模板：源文件注释里正是在解释**为什么**不画它。
  assert.doesNotMatch(skillsTpl, /活动视图/);
  assert.doesNotMatch(skillsTpl, /技能状态/);
  // 说明句照实写：面板里**没有**目录查询 / 筛选 / 排序。
  assert.match(skillsTpl, /可在 GitHub 社区浏览更多公开技能/);
});

test('手动安装有显式按钮，按钮与回车同一个 installSkill，且不挂假 loading', () => {
  const installBlock = skillsTpl.slice(
    skillsTpl.indexOf('class="install-row"'),
    skillsTpl.indexOf('skill-remediation-note'),
  );
  assert.match(installBlock, /@click="installSkill"/);
  assert.match(installBlock, /@keyup\.enter="installSkill"/);
  // `installSkill` 走 `withProgress`（长任务），不经过 `withLoading`：
  // `isLoading('…')` 对它永远 false，挂上去就是一个永远不转的 loading。
  assert.doesNotMatch(installBlock, /:loading="isLoading/);
  assert.match(installBlock, /:disabled="globalBusy \|\| !skillStore\.spec\.trim\(\)"/);
});

test('社区资源卡的样式留在 scoped，且复用全局 `.install-row` 而不是另写一份', () => {
  const style = scopedStyle(skills);
  // theme.css 走反棘轮（只许下调），单页专用的样式不进它。
  assert.doesNotMatch(stripComments(themeCss), /\.community-/);
  for (const cls of ['community-browse-row', 'community-title', 'community-meta', 'skill-remediation-note']) {
    assert.match(style, new RegExp(`\\.${cls}\\s*\\{`), `.${cls} 应在 scoped 块里`);
  }
  assert.match(skills, /<div class="install-row">/);
  assert.doesNotMatch(style, /\.community-install-control/);
  const css = stripComments(style);
  assert.match(ruleText(css, '.community-browse-row'), /border-bottom:\s*0/);
  assert.match(ruleText(css, '.community-install'), /border-top:\s*0/);
  const divider = ruleText(css, '.community-install::before');
  assert.match(divider, /height:\s*2px/);
  assert.match(divider, /background:\s*var\(--divider-strong\)/);
  assert.match(divider, /clip-path:\s*polygon\(0 50%, 20% 0, 80% 0, 100% 50%, 80% 100%, 20% 100%\)/);
});

test('公共能力用「接入」开关，不用内核切换器：技能页只用目标开关（包级或逐技能）', () => {
  // 内核维度是控件的属性：公共页不出现 FamilySwitch。安装与中央库是全局的，
  // 读哪个内核只由每个技能自己的 DSH / MiniMax 开关决定（2026-11-09 移除独立的
  // 「接入共享技能库」总开关——它只是把逐项开关做了一次与，等于第二层状态）。
  assert.match(skillsTpl, /skill\.mcode_enabled/);
  assert.doesNotMatch(skillsTpl, /<FamilySwitch/);
  assert.match(skills, /下次启动/);
  assert.doesNotMatch(skillsTpl, /skills_linked|setMcodeSkillsLinked|接入共享技能库/);
});

test('插件页的共享能力也用「接入」措辞，不再混「授权」口径', () => {
  const pluginsTpl = templateOf(readFileSync('ui/src/plugins/PluginsPanel.vue', 'utf8'));
  assert.match(pluginsTpl, /<MinimaxPluginTarget/);
  const target = readFileSync('ui/src/plugins/MinimaxPluginTarget.vue', 'utf8');
  const state = readFileSync('ui/src/plugins/targetState.js', 'utf8');
  assert.match(target, /MiniMax/);
  assert.match(state, /不影响 DeepSeek/);
});

// --- 同一页里不再有两个名字指同一份东西 ----------------------------------
//
// 2026-10-07 逐页比对设计稿时发现的两处。两处都不是排版问题，是**命名**问题：
// 同一个词在一屏里出现两次，或者两个不同的词指同一件事，用户要靠猜。

const versionsTpl = templateOf(versionsPanel);

test('内核版本页卡头叫「已安装 / N 个版本」，不复述页面标题也不与组标题重复', () => {
  // 设计稿 draft 2669-2673：卡头 = 已安装 / caption 2 个版本。原先卡头写的是
  // 「内核版本」——页面标题已经叫内核版本了，卡头再说一遍等于把整页的名字
  // 复述一次；而这一段真正在讲的是「本机装了哪几个」。
  assert.match(versionsTpl, cardTitle('已安装'));
  assert.match(versionsTpl, /个版本<\/span>/);
  // 组内那个 `<h3>已安装</h3>` 一并去掉，否则同一个词连着出现在两行。
  // 判据只数这两个标题标签，不数全文：「已安装」在发布列表里还作为**行内标记**
  // 出现一次（标出这个远端版本本机已经有了），那是另一个含义，不能一起禁掉。
  assert.equal((versionsTpl.match(new RegExp(cardTitle('已安装').source, 'g')) || []).length, 1);
  assert.equal((versionsTpl.match(/<h3>已安装<\/h3>/g) || []).length, 0);
});

const pluginsPanel = readFileSync('ui/src/plugins/PluginsPanel.vue', 'utf8');
const pluginsTpl = templateOf(pluginsPanel);

test('插件页统一列表：内置在前、自装在后同一张表，安装面板在卡头内、列表上方', () => {
  // Kami 合同 §7 / §8.4：内置与自装合并成一张列表；安装入口收进卡头，不再占列表下方。
  assert.doesNotMatch(pluginsTpl, /插件中心|dshfind|plugin-center-col|page-layout|catalog-|sourceTab|el-tabs|el-tab-pane/);
  assert.doesNotMatch(pluginsPanel, /searchCatalog|submitCatalogSearch|refineCatalog|loadCatalog|catalogLoading|installedTab|instance-state-chip/);

  const tableAt = pluginsTpl.indexOf('class="plugin-table"');
  const headAt = pluginsTpl.indexOf('class="plugin-table-head"');
  const builtinAt = pluginsTpl.indexOf('v-for="builtin in builtinList"');
  const communityAt = pluginsTpl.indexOf('v-for="row in view ? view.rows : []"');
  const installAt = pluginsTpl.indexOf('class="plugin-install-panel"');
  assert.ok(tableAt > 0 && headAt > tableAt, '统一列表要有表头');
  assert.ok(builtinAt > headAt && communityAt > builtinAt, '内置行在前，自装行紧随其后');
  const cardHeadAt = pluginsTpl.indexOf('class="card-head plugin-card-head"');
  assert.ok(cardHeadAt > 0 && installAt > cardHeadAt && installAt < tableAt, '安装面板在卡头内、统一列表上方');
  assert.ok(installAt < pluginsTpl.indexOf('class="plugin-head-actions"'), '安装区位于标题后、维护动作前，宽屏才能嵌进同一行');
  assert.doesNotMatch(pluginsTpl, /plugin-section-title">已安装插件/, '不再有独立自装分区');
  assert.doesNotMatch(pluginsTpl, /暂无自装插件/, '自装为 0 时不画空框');

  const head = pluginsTpl.slice(headAt, pluginsTpl.indexOf('<div class="entity-list"', headAt));
  assert.match(head, /名称及用途[\s\S]*状态与版本[\s\S]*DeepSeek[\s\S]*MiniMax[\s\S]*操作/);
  assert.match(pluginsTpl, /<div class="plugin-table" :class="\{ 'has-minimax': mcodeExperience \}">/);

  // 安装入口仍在；回车与按钮同走 installFromSpec。
  assert.match(pluginsTpl, /v-model="pluginStore\.spec"/);
  assert.match(pluginsTpl, /@keyup\.enter="installFromSpec"/);
  assert.match(pluginsTpl, /@click="installFromSpec"/);
  assert.match(pluginsTpl, /安装前检查并安装/);
  // 双目标安装勾选与远端目录都不存在（合同 §7.4）。
  assert.doesNotMatch(pluginsTpl, /安装目标|installTargets|target-checkbox/);
  // 记忆入口是「操作」列里的按钮，不再挂在目标列里。
  assert.match(
    pluginsTpl,
    /class="plugin-ops-cell"[\s\S]{0,400}记忆设置/,
    '记忆设置按钮要留在操作列',
  );
  assert.doesNotMatch(pluginsTpl, /去记忆页/, '旧文案已删除');
});

test('安装面板：卡头内响应式工具条，宽屏嵌入标题与动作之间，窄屏整行换行', () => {
  const css = stripComments(scopedStyle(pluginsPanel));
  assert.match(ruleText(css, '.plugin-card'), /container-type:\s*inline-size/);
  const head = ruleText(css, '.plugin-card-head');
  assert.match(head, /display:\s*grid/);
  assert.match(head, /grid-template-areas:\s*'title install actions'/);
  assert.match(ruleText(css, '.plugin-card-title'), /grid-area:\s*title/);
  assert.match(ruleText(css, '.plugin-head-actions'), /grid-area:\s*actions/);
  const panel = ruleText(css, '.plugin-install-panel');
  assert.match(panel, /grid-area:\s*install/);
  assert.match(panel, /display:\s*flex/);
  assert.match(panel, /flex-wrap:\s*wrap/);
  assert.match(panel, /padding:\s*0/);
  assert.match(panel, /border:\s*0/);
  assert.match(panel, /background:\s*transparent/);
  assert.doesNotMatch(panel, /border-top/, '已整合进卡头，不再画列表下方那段分隔线');
  const narrowAt = css.indexOf('@container (max-width: 1039px)');
  assert.ok(narrowAt > 0, '必须存在窄容器下把安装区落第二行的规则');
  const narrow = css.slice(narrowAt);
  assert.match(narrow, /grid-template-areas:\s*'title actions'\s*'install install'/);
  const row = ruleText(css, '.plugin-install-panel .install-row');
  assert.match(row, /flex:\s*1 1 320px/);
  assert.match(row, /margin-top:\s*0/);
  assert.match(pluginsTpl, /class="card-head plugin-card-head"/);
  assert.match(pluginsTpl, /<section class="plugin-install-panel">/);
  assert.doesNotMatch(pluginsTpl, /plugin-install-heading|plugin-install-title|installPanelTip/);
  assert.doesNotMatch(css, /\.plugin-install-heading|\.plugin-install-title/);
  assert.doesNotMatch(pluginsTpl, /class="section-divider plugin-install-head"/);
});

test('插件页：外层卡叫「插件管理」，无页签，「插件中心」作为界面名整体消失', () => {
  assert.match(pluginsTpl, /<h2 class="plugin-card-title">[\s\S]*?<span>插件管理<\/span>/);
  assert.doesNotMatch(pluginsTpl, /插件中心|插件仓库|dshfind|远端目录/);
  assert.doesNotMatch(pluginsPanel, /plugin-center-refresh|plugin-center-title|plugin-center-col/);
  assert.match(pluginsTpl, /<section class="plugin-install-panel">/);
  assert.doesNotMatch(pluginsTpl, /plugin-toolbar|plugin-section-title">内置插件/);
  assert.doesNotMatch(pluginsTpl, /tab-label|el-tabs/);
});

test('卡头 ⓘ 是纯图标：可见文字与 tooltip 内容说的是同一件事', () => {
  // 原先 ⓘ 旁边写着「数据来源于 dshfind.com」，而它的 tooltip 里讲的是插件存放
  // 路径与生效规则——鼠标停在字上弹出的是另一段话。改成纯图标后不再错配，
  // 也与技能页 / 概览页的 ⓘ 一致（见「提示收成图标」）。
  assert.match(pluginsTpl, /<el-tooltip[^>]*:content="installTip"[^>]*>\s*<el-icon class="head-tip-icon">/);
  assert.doesNotMatch(pluginsTpl, /plugin-center-source/);
  assert.doesNotMatch(stripComments(themeCss), /\.plugin-center-source/, '`.plugin-center-source` 已随模板删除');
});

// --- 设置页：两栏的卡分别归哪一栏 -------------------------------------------
//
// 2026-10-07 用户指出「左栏两张、右栏四张，左栏空一大截」，拍板按设计稿
// draft 2844 把后三张（数据迁移 / 环境回退点 / 深入排查）合并成「环境回退与
// 诊断」一张——它们同属「环境出问题时才动」，拆成四张只是把一个上下文摊成四段。
//
// 位置搬过三次：
//   · 2026-10-08 从右栏移到左栏（当时右栏被通知告警拉到两屏高）；
//   · 2026-11-02 又移回右栏末尾——「Defender 排除项」进左栏后右栏反而空出约 300px；
//   · 2026-11-05 改为按平台挂载：Defender 卡只在 Windows 出现，macOS 上左栏少了
//     一张、底部空出一大截，所以那张卡在非 Windows 落左栏末尾补位，Windows 仍留
//     右栏末尾。它抽成了 `EnvironmentDiagnosticsCard.vue`，两栏各一个互斥的条件
//     挂载点。
//
// 默认 DSH 形状：左栏三张（工作台 / 后台常驻 / Defender 排除项，Defender 仅
// Windows）、右栏两张（外观 / 任务通知）加诊断卡。2026-11-07 起「工作台」
// 是一张**两个内核共用**的卡：整卡不再按内核分叉，只有端口字段在卡内按内核出现
// （DSH 一个 Web UI 端口，MiniMax 两个实例端口）——整卡换掉会逼出两套重复表单。
// 「任务通知」是两个工作台共用的能力（2026-11-08）：标题不再按内核改文案，
// 完成记录的来源由列表里的 DSH / MiniMax chip 给出。
//
// 下面这几条盯的不只是「有几张卡」，还有**每一张归哪一栏**。上一版判据只数了
// `.card` 的总数、又只查了标题存在，于是名字里写着「右栏第二张」而实际从未判过
// 第几栏——卡被搬走之后它照样绿（2026-10-08 实测）。所以这里按 `.page-layout__col`
// 的位置切成两段分别断言：总数对、归属也对。
const settingsPanel = readFileSync('ui/src/shell/SettingsPanel.vue', 'utf8');
const settingsTpl = templateOf(settingsPanel);
const snapshotCard = readFileSync('ui/src/diagnostics/SnapshotCard.vue', 'utf8');
const bisectPanel = readFileSync('ui/src/diagnostics/BisectPanel.vue', 'utf8');
const environmentCard = readFileSync('ui/src/shell/EnvironmentDiagnosticsCard.vue', 'utf8');
const environmentTpl = templateOf(environmentCard);

/** 设置页模板块按列切开：左栏 / 右栏各自的模板块文本。 */
function settingsColumns() {
  const at = [...settingsTpl.matchAll(/<div class="page-layout__col">/g)].map((m) => m.index);
  assert.equal(at.length, 2, '设置页应是两列');
  return { left: settingsTpl.slice(0, at[1]), right: settingsTpl.slice(at[1]) };
}

/**
 * 设置页每张卡的标题，以及它落在哪一栏。
 *
 * **不能按字面搜标题再判它在哪一栏**：「工作台」这三个字在右栏那张卡里还作为
 * 表单 label 出现（「工作台不在前台才通知」），按字面搜会得出「工作台也在右栏」
 * 的结论。这里改为提取每张卡 `<h2>` 的**标题文字**，再按它在模板块里的位置归栏。
 */
function settingsCardTitles(source = settingsPanel) {
  const tpl = templateOf(source);
  const at = [...tpl.matchAll(/<div class="page-layout__col">/g)].map((m) => m.index);
  assert.equal(at.length, 2, '设置页应是两列');
  // 标题左侧那枚 `.card-title-icon` 的开标签里含 `<`，`([^<]+?)` 在 `<h2>` 之后
  // 立刻失配——于是五张卡的标题**一张都取不到**，断言会以「数组是空的」失败，
  // 而不是指着真正出问题的那张卡。把它作为可选前缀吃掉即可：仍然在**原文**上
  // 匹配，`m.index` 才能和上面那两个栏位下标对得上（先 replace 再 matchAll
  // 会让索引整体前移，于是每张卡都会被归到错误的栏）。
  return [
    ...tpl.matchAll(
      new RegExp(`<h2[^>]*>\\s*(?:${CARD_ICON_SPAN}\\s*)*([^<]+?)\\s*<`, 'g'),
    ),
  ]
    .map((m) => ({
      title: m[1].trim(),
      col: m.index < at[1] ? 'left' : 'right',
    }))
    // 取不到标题文字的卡不进表（例如后续再加的纯图标卡）；标题为纯文本的
    // 「任务通知」等卡必须在这里出现。
    .filter((item) => item.title);
}

function settingsAstColumns(source = settingsPanel) {
  const root = parse(source).descriptor.template.ast;
  const columns = astFindAll(root, (node) => node.tag === 'div' && astHasClass(node, 'page-layout__col'));
  assert.equal(columns.length, 2, '设置页应是两列');
  return columns.map((column) => column.children.filter((node) => node.type === 1));
}

const directive = (node, name) => (node.props || []).find((prop) => prop.type === 7 && prop.name === name);

function assertSettingsLayout(source) {
  const [left, right] = settingsAstColumns(source);
  assert.deepEqual(left.map((node) => node.tag), ['div', 'div', 'div', 'GlobalAgentsCard', 'EnvironmentDiagnosticsCard']);
  assert.equal(directive(left[3], 'if'), undefined, '全局规则卡必须所有内核共用，不能整卡 v-if');
  assert.equal(directive(left[3], 'show'), undefined, '全局规则卡必须所有内核共用，不能整卡 v-show');
  assert.deepEqual(right.map((node) => node.tag), ['div', 'div', 'div', 'EnvironmentDiagnosticsCard']);
  assert.ok([...left.slice(0, 3), ...right.slice(0, 3)].every((node) => astHasClass(node, 'card')),
    '各栏内联项必须是卡片');
  // 设置页是公共页：内核维度已从页面级降到控件级，这一页不许再读内核状态
  // （两个内核的端口都在同一张卡上，各自带来源标记）。
  assert.doesNotMatch(source, /instanceStore/, '设置页是公共页：不读内核状态');
  // 工作台是共用卡：整卡不许按内核分叉（字段分叉见下一条用例）。
  assert.equal(directive(left[0], 'if'), undefined, '工作台卡必须两个内核共用，不能整卡 v-if');
  assert.equal(directive(left[0], 'else'), undefined, '工作台卡不能再有互斥分支');
  assert.equal(directive(left[2], 'if')?.exp?.content, 'avTrustStore.supported', 'Defender 卡必须带平台门控');
  // 整体比对：栏位 + 标题 + 先后顺序一次说清。少比一项，下一次把卡搬回右栏
  // 就又是绿的。
  assert.deepEqual(settingsCardTitles(source), [
    { title: '工作台', col: 'left' },
    { title: '后台常驻', col: 'left' },
    // Defender 排除项（2026-11-02）：内核冷启动慢的主因是 Defender 对内核文件的
    // 首次打开扫描。启动后自动加入，这张卡说明现状并提供撤销。仅 Windows 显示。
    { title: 'Defender 排除项', col: 'left' },
    { title: '外观', col: 'right' },
    // 任务通知是两内核共用卡（2026-11-08）：标题固定，不再按内核贴品牌词、
    // 也不再有「DSH / DeepSeek 任务通知」这种只属于一个内核的名字。
    { title: '任务通知', col: 'right' },
    // 更新通道与 Star 提醒：同一张卡的两行偏好，说明常驻可见（切换通道的
    // 等待语义、提醒频率都要在选择前读到）。
    { title: '更新与提醒', col: 'right' },
  ], '设置卡标题和栏位必须保留默认布局；工作台是共用卡');
  assert.equal(directive(left[4], 'if')?.exp?.content, '!isWindowsPlatform',
    '非 Windows 时诊断卡补到左栏末尾');
  assert.equal(directive(right[3], 'if')?.exp?.content, 'isWindowsPlatform',
    'Windows 时诊断卡留在右栏末尾');
}

test('设置页两栏保留默认布局，工作台卡两个内核共用', () => {
  assertSettingsLayout(settingsPanel);
});

test('设置页判据拒绝把工作台卡整卡分叉或破坏默认诊断布局', () => {
  for (const [before, after, error] of [
    [
      '<div class="card">\n      <h2 class="card-title-with-tip">',
      '<div v-if="isMcode" class="card">\n      <h2 class="card-title-with-tip">',
      /工作台卡必须两个内核共用/,
    ],
    [
      '<GlobalAgentsCard />',
      '<GlobalAgentsCard v-if="isMcode" />',
      /全局规则卡必须所有内核共用/,
    ],
    [
      '<EnvironmentDiagnosticsCard v-if="isWindowsPlatform" />',
      '<EnvironmentDiagnosticsCard v-if="isWindowsPlatform && !isMcode" />',
      /Windows 时诊断卡/,
    ],
  ]) {
    const changed = settingsPanel.replace(before, after);
    assert.notEqual(changed, settingsPanel, '反向验证必须改到被测模板');
    assert.throws(() => assertSettingsLayout(changed), error);
  }
});

// 2026-11-07 用户要求：共用 UI 的 Tab 切换只为「最小 UI 变化」服务，不要整卡隔离
// 出两套重复页面。所以工作台卡内两个内核的端口**并排摆着**（不再按内核分叉——
// 这一页是公共页，不读内核状态），表单与保存按钮必须各只有一份——整卡换掉时
// 这两条会同时红。
test('工作台卡两个内核的端口并排摆着，表单与保存按钮各一份', () => {
  const [left] = settingsAstColumns();
  const form = left[0].children.find((node) => node.tag === 'el-form');
  assert.ok(form, '工作台卡要有 el-form');
  const groups = form.children.filter((node) => node.tag === 'fieldset');
  assert.equal(groups.length, 3, 'Antigravity 与两套端口使用独立语义分组');
  assert.equal(directive(groups[0], 'if'), undefined, 'Antigravity 分组恒显（内容随状态为空）');
  assert.equal(directive(groups[1], 'if'), undefined, 'DSH 稳定端口恒显');
  assert.equal(directive(groups[2], 'if')?.exp?.content, 'mcodeExperience',
    'MiniMax 实验端口整组仅在体验开启时出现');
  for (const group of groups) assert.ok(group.children.some((node) => node.tag === 'legend'));
  const items = [
    ...groups.flatMap((group) => group.children.filter((node) => node.tag === 'el-form-item')),
    ...form.children.filter((node) => node.tag === 'el-form-item'),
  ];
  assert.equal(items.length, 4,
    '工作台卡应是 DSH 端口 + MiniMax 工作台端口 + MiniMax App 端口 + 保存按钮那一行');
  const label = (node) => {
    const prop = (node.props || []).find((item) => item.name === 'label' || item.arg?.content === 'label');
    return prop?.value?.content ?? prop?.exp?.content;
  };
  assert.equal(label(items[0]), 'Web UI 端口', 'DeepSeek 端口那一行恒显示（内核由 legend 标出，标签不再重复）');
  assert.equal(directive(items[0], 'if'), undefined, 'DSH 端口那一行两个内核共用');
  assert.equal(label(items[1]), 'Web UI 端口');

  assert.equal(label(items[2]), 'App 端口');

  // 保存按钮单独占一行：它存的是这张卡上的全部端口，挂在某一行端口的格子里会
  // 让人以为它只存那一个。
  assert.equal(label(items[3]), undefined, '保存按钮那一行没有标签');
  const saveRow = items[3].children.find((node) => node.tag === 'div');
  assert.ok(saveRow && saveRow.children.some((node) => node.tag === 'el-button'),
    '保存按钮在自己的 form-item 里');

  const count = (pattern) => (settingsTpl.match(pattern) || []).length;
  assert.equal(count(/@click="onSavePorts"/g), 1, '保存按钮两个内核共用一个');
  assert.equal(count(/@click="onSave"\b/g), 0, '旧的 DSH 专用保存入口不许回来');
  assert.equal(count(/v-model="port"/g), 1, 'DSH 端口输入框只有一份');
  assert.equal(count(/v-model="mcodePort"/g), 1);
  assert.equal(count(/v-model="mcodeMiniappPort"/g), 1);
  assert.match(
    readFileSync('ui/src/kernel/mcode.js', 'utf8'),
    /invoke\('save_mcode_ports'/,
    '保存动作必须走 kernel/mcode.js 的 store 动作',
  );
});

// --- 设置页：端口行必须一行 -------------------------------------------------
//
// 2026-10-11 用户报「端口 + 保存配置折成两行」。根因不是窗口窄，是**当时的默认
// 宽度下余量只有约 1px**：1040 − 侧栏 224 − main 左右 padding 40 = 776 → 两列
// 栅格各 382 → 减 .card padding 32 = 350 → 减 label-width 100 = 250 可用；
// 而这一行要 132(输入框) + 8(gap) + ≈109(按钮) = 249。
// （2026-10-25 侧栏收窄到 157px 后这行余量回到 ~68px，但**机制判据照钉**：
// 字号、图标、Element 版本任一漂移都可能把余量重新吃光，机制比数字活得久。）
//
// 判据因此钉**机制的一对**，而不是「某个宽度数字」——宽度数字会随字号、图标、
// Element 版本一起漂，守它等于守一个必然会作废的巧合。两半缺一，退法还不同：
//   · 只有 nowrap → 不折行了，但改成横向溢出，窄窗得横向滚动才能看到整行；
//   · 只有可收缩 → 仍然折行，因为 `.btn-row` 默认 flex-wrap: wrap，先换行。
// 只有「不换行 + 输入框肯缩」同时成立，这一行才真的挤得下。
test('端口行只放输入框；保存按钮单独一行（存的是这张卡上的全部端口）', () => {
  assert.equal(effectiveDeclaration(['settings-port-row'], RULES, 'flex-wrap'), 'nowrap');
  assert.equal(
    effectiveDeclaration(['settings-port'], RULES, 'flex'),
    '0 1 136px',
    '收缩因子必须是 1（0 只让输入框不许缩，缺它就等于没写这条）',
  );
  // min-width 是地板。flex 子项的收缩下限默认是 auto（= min-content），
  // 缺它时收缩压根轮不到输入框，nowrap 就退化成横向裁切。96px 仍放得下
  // 5 位端口号（上限 65535）与右侧步进器。
  assert.equal(effectiveDeclaration(['settings-port'], RULES, 'min-width'), '96px');
  // 模板上这一行必须同时挂两个类：nowrap 挂在没装按钮的别处，下面的
  // CSS 断言照样全绿。
  assert.match(settingsTpl, /class="btn-row settings-port-row"/);
  // 保存按钮不在任何一行端口里：这张卡上摆着两个内核的端口，一个按钮把两套各存
  // 各的；挂在其中一行的格子里会让人以为它只存那一个。
  const saveAt = settingsTpl.indexOf('保存端口');
  assert.ok(saveAt > 0, '保存按钮必须在模板里');
  const portsBeforeSave = settingsTpl.slice(settingsTpl.indexOf('Web UI 端口'), saveAt);
  assert.doesNotMatch(portsBeforeSave, /保存端口/, '保存按钮不许挂在某个端口那一行里');
});

test('全局 .btn-row 仍然允许折行（不许拿它当这次修复的杠杆）', () => {
  // 同页「任务通知」卡的 .settings-form 里还有带说明文字的行（切走或窗口被遮挡
  // 时才提醒），那些在窄窗口下**应该**折行。把 .btn-row 全局改成 nowrap 会把
  // 说明文字挤没，而它离这条判据看着无关。
  assert.equal(effectiveDeclaration(['btn-row'], RULES, 'flex-wrap'), 'wrap');
});

test('「环境回退与诊断」的 caption 走 head-meta + muted', () => {
  const { left } = settingsColumns();
  assert.match(environmentTpl, cardTitle('诊断与恢复'));
  // caption 走既有的 head-meta + muted，不为这一处新增 .card-caption。
  assert.match(environmentTpl, /出问题时使用/);
  // 左栏是共用的工作台卡 / 后台常驻 / Defender 三张；
  // 按平台换栏的诊断卡是独立组件，卡身不在这份模板里。
  const [leftNodes, rightNodes] = settingsAstColumns();
  const leftCards = leftNodes.filter((node) => astHasClass(node, 'card'));
  const rightCards = rightNodes.filter((node) => astHasClass(node, 'card'));
  assert.equal(leftCards.length, 3, '左栏是共用工作台卡与两张共用卡');
  assert.equal(directive(leftCards[0], 'if'), undefined, '工作台卡两个内核共用');
  assert.match(
    left,
    /v-if="avTrustStore\.supported"[\s\S]*?Defender 排除项/,
    'Defender 卡必须带 Windows 平台门控',
  );
  assert.equal(rightCards.length, 3, '右栏为外观 / 任务通知 / 更新与提醒');
});

test('「环境回退与诊断」是一张卡里的三个行式条目', () => {
  // `.page-list` 是全仓共用的行式列表原语（theme.css），三个条目都落在它里面。
  const listStart = environmentTpl.indexOf('<div class="page-list diagnostics-list">');
  assert.ok(listStart > 0, '那张卡该有一个 .page-list 列表');
  // 两个组件必须在列表**内部**：它们是 Fragment，行与明细直接落进这个栅格。
  assert.match(environmentTpl.slice(listStart), /<SnapshotCard \/>\s*<BisectPanel \/>/);
  for (const [label, tpl, title] of [
    ['环境备份', templateOf(snapshotCard), '环境备份'],
    ['插件冲突排查', templateOf(bisectPanel), '插件冲突排查'],
    ['那张卡', environmentTpl.slice(listStart), '启动诊断'],
  ]) {
    // 标题换行排版，所以标题文字前面允许多余空白。
    assert.match(tpl, new RegExp(`class="page-list-title">\\s*${title}`), `${label}：${title} 应是 page-list 的一行`);
  }
  // 启动诊断是真跳转，不是有内容的展开层。`openStartupDiagnosis`
  // 在 `<script>` 里（模板只调组件自己定义的 openStartupRun），所以这一处读全文。
  assert.match(environmentTpl, /@click="openStartupRun"/);
  assert.match(environmentCard, /openStartupDiagnosis\(/);
});

test('环境回退点与深入排查渲染成行，不再自带 .card 外框', () => {
  // 组件根节点是 Fragment：行是常驻的，明细与告警是它的兄弟节点，直接落进
  // 同一个 `.page-list` 栅格。曾经它们各自是 `<div class="card …">`，
  // 套进共享卡里就会出现卡中卡。
  // 正则收在 `card` 后面不加任何字符：`card-info-tooltip` / `card-head` 是
  // 别的 class，不能一起禁掉（第一版写得太宽，把这两个也判成卡外框了）。
  for (const [label, src, family] of [
    ['环境回退点', snapshotCard, 'snapshot'],
    ['深入排查', bisectPanel, 'bisect'],
  ]) {
    const tpl = templateOf(src);
    assert.doesNotMatch(tpl, /<div class="card(?![\w-])/, `${label} 不应再渲染自己的 .card 外框`);
    // `page-list-row` 后面允许跟修饰类：环境回退点那一行带三个动作，而设置页
    // 那张卡的内净宽只有约 343px，并排放不下「环境回退点ⓘ」——2026-10-10 给它
    // 加了 `page-list-row--stacked` 显式改成上下两排（理由见 SnapshotCard
    // 的 scoped 注释）。这里只放宽到「行仍是模板的根节点」这一条，它带不带
    // 修饰类不该由这条判据决定。
    assert.match(tpl, /^<template>\s*<div class="page-list-row\b/, `${label} 的第一个根节点应是那一行`);
    assert.doesNotMatch(stripComments(themeCss), new RegExp(`\\.${family}-card`));
  }
});

test('收起的只有明细：状态说明与告警常驻在闸门之外', () => {
  // 「收起」省的是那一屏十几行列表，不是状态本身。headline 挪到
  // `.page-list-meta`（次行常驻），drifted 与 conclusion 两条告警不进闸门——
  // 排查跑几分钟时用户唯一能看懂的进度，恰恰不能被藏起来。
  const snapTpl = templateOf(snapshotCard);
  assert.match(snapTpl, /<p class="page-list-meta">\{\{ view \? headline\(view\) : '正在读取…' \}\}<\/p>/);
  assert.doesNotMatch(snapTpl, /v-if="open && drifted"/);
  const bisectTpl = templateOf(bisectPanel);
  assert.match(bisectTpl, /<p class="page-list-meta">\{\{ view \? bisectHeadline\(view\) : '正在读取…' \}\}<\/p>/);
  assert.doesNotMatch(bisectTpl, /v-if="open && view && view\.conclusion"[\s\S]{0,80}show-icon/);
});

test('恢复 / 刷新 / 开始排查 / 停止四个动作都在行上，不进展开层', () => {
  // 用户 2026-10-07 的硬要求是「对齐过程中原本的功能不能丢失」。这条钉的是
  // 最容易被折叠掉的那一档：安全网的动作全部留在常驻行上，「查看」只开明细。
  const snapRow = templateOf(snapshotCard).slice(0, templateOf(snapshotCard).indexOf('</div>\n\n  <el-alert'));
  for (const action of ['restoreLastGood', 'loadSnapshots(true)']) {
    assert.match(snapRow, new RegExp(action.replace(/[()']/g, '\\$&')), `环境回退点行上缺 ${action}`);
  }
  const bisectRow = templateOf(bisectPanel).slice(0, templateOf(bisectPanel).indexOf('</div>\n\n  <el-alert'));
  for (const action of ['abortBisect', 'onStart']) {
    assert.match(bisectRow, new RegExp(action), `深入排查行上缺 ${action}`);
  }
});

test('行式列表的次行说明不截断成一行（有意偏离设计稿的 nowrap）', () => {
  // draft 1459-1470 的 `.page-list-meta` 是 nowrap + 省略号。这里放开换行：
  // 这一处的次行是 `headline(view)` 那类整句状态说明，截成一行就分不出
  // 「还没成功启动过」和「文档损坏」。层叠后仍然是换行的。
  assert.equal(effectiveDeclaration(['page-list-meta'], RULES, 'white-space'), null);
  assert.match(ruleText(stripComments(themeCss), '.page-list-row'), /border-bottom:\s*1px solid var\(--border-soft\)/);
  const scoped = stripComments(scopedStyle(environmentCard));
  assert.match(ruleText(scoped, '.diagnostics-list > :deep(.page-list-row)'), /border-bottom:\s*0/);
  const divider = ruleText(scoped, '.diagnostics-list > :deep(.page-list-row:not(:last-child))::after');
  assert.match(divider, /height:\s*2px/);
  assert.match(divider, /background:\s*var\(--divider-strong\)/);
  assert.match(divider, /clip-path:\s*polygon\(0 50%, 20% 0, 80% 0, 100% 50%, 80% 100%, 20% 100%\)/);
  // 收尾那条的判定收在列表的直接子级上：Fragment 展开后明细也是直接子级，
  // 按行判 `:last-child` 会把展开内容当收尾行，连带抹掉上面的分隔线。
  assert.match(themeCss, /\.page-list > \*:last-child \{/);
  assert.doesNotMatch(themeCss, /\.page-list-row:last-child \{/);
});

test('内核版本页维持一张卡竖排：有意保留的偏差，不是漏改', () => {
  // draft 709-728 的 `.versions-layout` 是两列栅格，用户 2026-10-07 拍板
  // **不改**。理由记在 ui/AGENTS.md：这一屏已经调稳，三处行为依赖当前竖排
  // ——发布列表的 z-index 层叠、淡出带移除后的裁切行为、以及为 120px 限高
  // 量过的磁盘区 6+9px 间距。改两列要连这三条一起重调，而收益只是左右各短一点。
  //
  // 钉住的是「整页只有一张卡、没有两列栅格」这个**形状**，不是某个类名：
  // 设计稿那份 `.versions-layout` 从未进过 theme.css，拿它当判据等于
  // 断言一个本仓库不存在的符号（第一版就是这么写的，红的是判据不是代码）。
  assert.equal((versionsTpl.match(/<div class="card\s/g) || []).length, 1);
  assert.doesNotMatch(versionsTpl, /page-layout|grid-template-columns/);
  assert.doesNotMatch(stripComments(themeCss), /\.versions-layout/);
});

// --- 内核版本页两栏之间那道竖线（2026-10-07 用户要求「不贯通」）--------------
//
// 用户指着一张截图说「左右功能块中间增加纵向分割线，**不贯通**」。右栏是带内部
// 滚动的长列表，它自己的 `.release-list-box` 本来就有边框和底色，边界不缺；线若
// 一路通到卡片底边，这一屏会被读成两个并排窗格，而不是一张卡里的两组清单。
//
// 两条判据分别钉住「为什么不是通栏线」的两个环节，缺一环它就退回去：
// 左栏不按内容收 → 线被拉高；线改用 border 画 → 线跟着元素高度走。
function ruleText(css, selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const m = css.match(new RegExp(`${escaped}\\s*\\{([^}]*)\\}`));
  assert.ok(m, `必须能找到 ${selector}`);
  return m[1];
}
/** 扫出「选择器命中 `pattern` 且规则体里含 `decl`」的全部规则，返回 [选择器, 规则体]。 */
function rulesWith(css, selectorPattern, decl) {
  return [...css.matchAll(/([^{}]+)\{([^}]*)\}/g)]
    .filter(([, sel, body]) => selectorPattern.test(sel) && body.includes(decl))
    .map(([, sel, body]) => [sel.trim(), body]);
}
const versionsScoped = stripComments(scopedStyle(versionsPanel));

test('两栏之间的竖线不贯通：左栏按内容高度收，线只跟着已安装那几行', () => {
  // 主语是 `.list-group:first-child:not(...)`，全仓唯一，直接读规则文本，
  // 不走 effectiveDeclaration（见文件头那批「主语被复用就别信它」的坑）。
  // 判据不拿「我传进去的选择器」当证据——那只是调用点的字面量，改判据它照样绿；
  // 要从**文件里**把真正设了 align-self 的那条规则捞出来，再看它的选择器。
  const hits = rulesWith(versionsScoped, /\.updates-lists\s*>\s*\.list-group/, 'align-self: start');
  assert.equal(hits.length, 1, `应当恰好有一条让左栏按内容高度收的规则，实际 ${hits.length} 条`);
  const [selector, body] = hits[0];
  assert.match(body, /align-self:\s*start/);
  assert.match(selector, /:first-child/, '收高度的必须是左栏（第一栏），右栏要继续与卡片齐平');
  // 空态必须排除在外：`.installed-list` 一旦不伸展，下面那条
  // `justify-content: center` 就没有可分配空间，el-empty 会被顶回标题下方。
  assert.match(selector, /:not\([^)]*\.el-empty/, '空态那一栏要保持伸展，否则空列表的居中会失效');
});

test('两栏之间的竖线已随账页皮肤删除（两套主题都不画）', () => {
  // 2026-11-02：浅色也采用夜航日志账页语言后，原来的 2px 竖向刻蚀线不再是这套
  // 设计的一部分——两套主题都不画。判据反向钉住：伪元素规则不存在，也不许用
  // border-left 补回来。
  assert.doesNotMatch(
    versionsScoped,
    /\.installed-list::after/,
    '两栏竖线的 ::after 规则应已删除',
  );
  assert.doesNotMatch(
    versionsScoped,
    /installed-list[^}]*border-(left|right)/,
    'border 跟着元素自身高度走，画出来就是通栏线——两栏竖线已整体删除，不许退回 border',
  );
});

// --- 内嵌插件行并进社区插件列表（2026-10-09 用户截图）------------------------
//
// 内嵌的 openai-oauth 此前是 `.entity-list` **外面**一条自带下缘刻蚀线的裸行
// （`.builtin-strip` 另有一份 padding 与字号）：没有卡片的边框与圆角，扫一眼就是
// 「另一个东西」。并进列表当第一行之后，它与下面那些行共用同一套外壳，差别只剩
// 右侧动作（没有安装 / 更新 / 卸载，只有启停开关）。
test('内置插件与自装同表：内置行挂绿色火漆印，自装行挂橙色三方印，来源类型不丢', () => {
  const src = readFileSync('ui/src/plugins/PluginsPanel.vue', 'utf8');
  const tpl = templateOf(src);
  const rowAt = tpl.indexOf('class="entity-row plugin-row builtin-row"');
  assert.ok(rowAt > 0, '内置行必须带 builtin-row');
  const rowStart = tpl.lastIndexOf('<div', rowAt);
  assert.match(
    tpl.slice(rowStart, rowAt),
    /v-for="builtin in builtinList"/,
    '内置行由 builtinList 逐个渲染（内置插件不止一个）',
  );
  const row = tpl.slice(rowAt, tpl.indexOf('class="entity-row plugin-row"', rowAt + 10));
  assert.match(row, /class="entity-name"/, '名称走 .entity-name');
  assert.match(row, /class="plugin-seal plugin-seal--builtin"[\s\S]{0,200}>内置<\/span>/, '只内置项带绿色「内置」火漆印');
  assert.doesNotMatch(row, /origin-chip-builtin/, '内置行不再另挂来源 chip');
  assert.match(row, /\{\{ builtin\.displayName \}\}/, '名称用后端下发的 displayName');
  assert.match(row, /v-if="builtin\.hasAccountCard"/, '账户卡由后端 hasAccountCard 决定');
  assert.doesNotMatch(tpl, /builtin-strip/, '模板里不该再有 builtin-strip');

  const communityAt = tpl.indexOf('class="entity-row plugin-row"', rowAt + 10);
  const communityEnd = tpl.indexOf('class="entity-row plugin-row plugin-row--skeleton"', communityAt);
  const community = tpl.slice(communityAt, communityEnd > communityAt ? communityEnd : undefined);
  assert.match(
    community,
    /class="plugin-seal"[\s\S]{0,120}isRecommended\(row\.name, row\.origin\) \? 'plugin-seal--recommended' : 'plugin-seal--third'[\s\S]{0,600}isRecommended\(row\.name, row\.origin\) \? '推荐' : '三方' \}\}<\/span>/,
    '自装行按是否内置推荐挂「推荐」/「三方」火漆印（内置推荐装好后仍标出来源）',
  );
  assert.match(community, /originLabel\(row\.origin\)/, '旧来源类型仍放进标题与可访问名，不能丢');
  assert.match(
    community,
    /:aria-label="\(isRecommended\(row\.name, row\.origin\) \? '内置推荐插件，来源 ' : '第三方插件，来源 '\) \+ originLabel\(row\.origin\)"/,
  );
  assert.doesNotMatch(community, /class="origin-chip/, '三方行用火漆印替代旧来源 chip');
});

test('未安装的内置推荐插件单独占一行：蓝色「推荐」印 + 安装按钮', () => {
  const src = readFileSync('ui/src/plugins/PluginsPanel.vue', 'utf8');
  const tpl = templateOf(src);
  const at = tpl.indexOf('class="entity-row plugin-row recommended-row"');
  assert.ok(at > 0, '推荐行必须有自己的类名，不能和自装行混着数');
  const row = tpl.slice(tpl.lastIndexOf('<div', at), tpl.indexOf('<!-- 首次状态未返回时显示骨架', at));
  assert.match(row, /v-for="plugin in recommendedRows"/);
  assert.match(row, /class="plugin-seal plugin-seal--recommended"[\s\S]{0,200}>推荐<\/span>/);
  assert.match(row, /@click="installRecommended\(plugin\)"/);
  assert.match(row, /未安装/);
});

test('列表行 hover 底板左右留白：文字不贴着底色边缘', () => {
  // 2026-11-10 用户截图：Ponytail 行 hover 后底色从左缘直接铺到文字上，
  // 「Ponytail」看起来像被底板切掉一截。行内左右各留 12px，与 .page-row 同档。
  const padding = effectiveDeclaration(subjectTokens('.entity-row'), RULES, 'padding');
  assert.equal(
    padding,
    '10px 12px',
    `列表行的左右内边距丢了，hover 底色会贴住文字（当前 ${padding}）`,
  );
});

// --- 插件来源火漆印（2026-12-17 按真实红蜡印参考重做）------------------------
//
// 内置行统一绿色「内置」印，自装行统一橙色「三方」印，内置推荐行统一蓝色「推荐」印。
// 修饰类挂在各自的 v-for 行上，不按插件 id 写死。判据钉住：圆润不规则的蜡边、厚凸起外缘、
// 凹下的内盘、旋转文字，以及两档内盘/字色的 4.5:1 对比度。
test('来源火漆印：绿色内置、橙色三方、蓝色推荐，圆润蜡边、双层凹内盘与正楷阴刻文字', () => {
  const src = readFileSync('ui/src/plugins/PluginsPanel.vue', 'utf8');
  const tpl = templateOf(src);
  assert.equal(
    (tpl.match(/plugin-seal--builtin/g) || []).length,
    1,
    '全模板只有内置行这一枚绿色火漆印',
  );
  assert.equal((tpl.match(/plugin-seal--third/g) || []).length, 1, '全模板只有自装行这一枚橙色火漆印');
  assert.equal((tpl.match(/plugin-seal--recommended/g) || []).length, 2, '推荐行与已安装的推荐行各引用一次蓝色火漆印');
  const css = stripComments(scopedStyle(src));
  const seal = css.match(/\n\.plugin-seal\s*\{([^}]*)\}/)?.[1];
  assert.ok(seal, '必须能找到 .plugin-seal 的独立规则（不能只命中 .plugin-name-cell > .plugin-seal）');
  assert.match(seal, /isolation:\s*isolate/, '必须建独立层叠上下文，避免 ::before 凹盘被盖在背景之下');
  assert.match(seal, /width:\s*40px/);
  assert.match(seal, /height:\s*38px/);
  assert.match(seal, /border-radius:\s*44% 56% 48% 52% \/ 53% 45% 55% 47%/, '不规则的蜡滴轮廓');
  assert.match(seal, /clip-path:\s*path\('M20 1\.2 C[^']+Z'\)/, '圆润有机的蜡边，不是多边形锯齿');
  assert.match(seal, /filter:\s*drop-shadow\(/, '裁边后的外投影');
  assert.match(seal, /radial-gradient\(/, '蜡边左上高光与右下反光');
  assert.match(seal, /linear-gradient\(/, '蜡面主渐变');
  assert.match(seal, /box-shadow:/, '厚边的外凸内影');
  assert.match(seal, /font-family:\s*'Kaiti SC'[^;]*'KaiTi'[^;]*'楷体'/, '正楷字体栈');
  assert.match(seal, /transform:\s*rotate\(-5deg\)/, '印章轻微旋转');
  assert.match(seal, /color:\s*var\(--seal-ink(?:,[^)]+)?\)/);
  assert.match(seal, /text-shadow:\s*var\(--seal-text-shadow\b/);
  assert.doesNotMatch(seal, /var\(--builtin\)/, '新火漆印不再沿用旧的紫色内置色');
  const core = ruleText(css, '.plugin-seal::before');
  assert.match(core, /inset:\s*5px/, '厚蜡边留出 5px 宽度');
  assert.match(core, /z-index:\s*-1/, '内盘在文字之下、外缘渐变之上');
  assert.match(core, /border-radius:\s*50%/, '内盘是圆形凹面');
  assert.match(core, /background:\s*linear-gradient\(146deg, var\(--seal-center-hi\b/, '内盘用立体凹面渐变');
  assert.match(core, /inset 2px 2\.5px 4px rgb\(0 0 0 \/ 0\.52\)/, '内盘上缘深内阴影');
  const ring = ruleText(css, '.plugin-seal::after');
  assert.match(ring, /inset:\s*7\.5px/, '内盘阴刻细环');
  assert.match(ring, /border-radius:\s*50%/);

  const builtin = ruleText(css, '.plugin-seal--builtin');
  assert.match(builtin, /--seal-mid:\s*#197a45/, '内置印外缘为翠绿');
  assert.match(builtin, /--seal-center-hi:\s*#2ba663/, '内置印内盘为柔和绿面');
  assert.match(builtin, /--seal-center-lo:\s*#219657/);
  assert.match(builtin, /--seal-ink:\s*#041c0e/, '内置印用深墨绿阴刻字');
  const third = ruleText(css, '.plugin-seal--third');
  assert.match(third, /--seal-mid:\s*#c95a0c/, '三方印外缘为琥珀橘');
  assert.match(third, /--seal-center-hi:\s*#e87d1e/, '三方印内盘为柔和橘面');
  assert.match(third, /--seal-center-lo:\s*#cf6410/);
  assert.match(third, /--seal-ink:\s*#240900/, '三方印用深棕阴刻字');
  const recommended = ruleText(css, '.plugin-seal--recommended');
  assert.match(recommended, /--seal-mid:\s*#1f5ca8/, '推荐印外缘为霁蓝');
  assert.match(recommended, /--seal-center-hi:\s*#478ee0/, '推荐印内盘为柔和蓝面');
  assert.match(recommended, /--seal-center-lo:\s*#3a82d6/);
  assert.match(recommended, /--seal-ink:\s*#051329/, '推荐印用深靛蓝阴刻字');
  for (const [label, body] of [['内置', builtin], ['三方', third], ['推荐', recommended]]) {
    assert.match(body, /--seal-hi:\s*#[0-9a-f]{6}/i, `${label}印缺亮面`);
    assert.match(body, /--seal-lo:\s*#[0-9a-f]{6}/i, `${label}印缺暗面`);
    assert.match(body, /--seal-center-hi:\s*#[0-9a-f]{6}/i, `${label}印缺内盘亮面`);
    assert.match(body, /--seal-center-lo:\s*#[0-9a-f]{6}/i, `${label}印缺内盘暗面`);
    assert.match(body, /--seal-text-shadow:/, `${label}印缺凸字光影`);
  }
  const color = (body, name) => body.match(new RegExp(`${name}:\\s*(#[0-9a-f]{6})`, 'i'))?.[1];
  const luminance = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((v) => v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)
    .reduce((sum, v, i) => sum + v * [0.2126, 0.7152, 0.0722][i], 0);
  const contrast = (a, b) => {
    const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
    return (hi + 0.05) / (lo + 0.05);
  };
  for (const [label, body] of [['内置', builtin], ['三方', third], ['推荐', recommended]]) {
    const ink = color(body, '--seal-ink');
    for (const disk of ['--seal-center-hi', '--seal-center-lo']) {
      const ratio = contrast(ink, color(body, disk));
      assert.ok(ratio >= 4.5, `${label}印 ${ink} 压 ${disk} 只有 ${ratio.toFixed(2)}:1，低于 4.5:1`);
    }
  }
});

// --- 内核族切换（2026-11-07：内核维度是控件的属性，不是页面的属性）------------
//
// 顶部那条内核族页签（KernelTabs.vue）整条删除：页签条读起来是「下面这一页换
// 内容」，而内核维度只是那几个与内核指向性绑定的控件的属性。切换器改成分段控件
// FamilySwitch.vue，只用于概览与内核版本；公共页（用量分析 / 插件 / 技能 / 记忆 / 设置）
// 不出现内核切换器。
const appVue = readFileSync('ui/src/App.vue', 'utf8');
const instanceJs = readFileSync('ui/src/kernel/instance.js', 'utf8');
const familySwitch = readFileSync('ui/src/kernel/FamilySwitch.vue', 'utf8');
const KERNEL_TABS_FILE = 'ui/src/kernel/KernelTabs.vue';
// 两个绑定页分别管理各自的内核选择。
const BOUND_PAGES = {
  'ui/src/shell/OverviewPanel.vue': readFileSync('ui/src/shell/OverviewPanel.vue', 'utf8'),
  'ui/src/kernel/VersionsPanel.vue': readFileSync('ui/src/kernel/VersionsPanel.vue', 'utf8'),
};
// 两个绑定页各一份选择：文件 → pageFamilies 的键。
const PAGE_FAMILY_KEYS = {
  'ui/src/shell/OverviewPanel.vue': 'overview',
  'ui/src/kernel/VersionsPanel.vue': 'versions',
};
// 公共页共用骨架，数据可区分来源，但模板里不挂内核切换器。
const PUBLIC_PAGES = {
  'ui/src/usage/UsageAnalysisPanel.vue': readFileSync('ui/src/usage/UsageAnalysisPanel.vue', 'utf8'),
  'ui/src/plugins/PluginsPanel.vue': readFileSync('ui/src/plugins/PluginsPanel.vue', 'utf8'),
  'ui/src/skills/SkillsPanel.vue': readFileSync('ui/src/skills/SkillsPanel.vue', 'utf8'),
  'ui/src/memory/MemoryPanel.vue': readFileSync('ui/src/memory/MemoryPanel.vue', 'utf8'),
  'ui/src/shell/SettingsPanel.vue': readFileSync('ui/src/shell/SettingsPanel.vue', 'utf8'),
};

/** 模板里 `<FamilySwitch` 的挂载次数（数次数，不止 match）。 */
function familySwitchMounts(source) {
  return (templateOf(source).match(/<FamilySwitch\b/g) || []).length;
}

/** 页头（`.page-head`）里的 `<FamilySwitch` 挂载次数。 */
function familySwitchInPageHead(source) {
  const root = parse(source).descriptor.template.ast;
  return astFindAll(root, (node) => node.tag === 'div' && astHasClass(node, 'page-head')).reduce(
    (sum, head) => sum + astFindAll(head, (node) => node.tag === 'FamilySwitch').length,
    0,
  );
}

/** `.vue` 的脚本块（JS 注释已剥）。 */
function scriptOf(src) {
  return src
    .slice(src.indexOf('<script'), src.indexOf('</script>'))
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/^\s*\/\/.*$/gm, '');
}

function assertFamilySwitchPlacement(app, bound, publicPages) {
  // 顶部那条页签条整条删掉：App.vue 不许再挂它。
  const mounts = astFindAll(parse(app).descriptor.template.ast, (node) => node.tag === 'KernelTabs');
  assert.equal(mounts.length, 0, 'App.vue 不许再挂内核族页签条');
  // 页面级闸门也没了：App.vue 的脚本里不许再有「实验构建才显示」这个开关。
  assert.doesNotMatch(scriptOf(app), /kernelTabsEnabled/, 'App.vue 不许再有页面级内核族闸门');
  // 切换器只属于两个绑定页：挂在 App.vue 顶部就又变回页签条了。
  assert.equal(familySwitchMounts(app), 0, '切换器不许挂在 App.vue 顶部：它只属于两个绑定页');
  // 两个绑定页各绑自己那一份选择，且只写自己那一页。
  for (const [file, source] of Object.entries(bound)) {
    assert.ok(familySwitchMounts(source) >= 1, `${file} 必须带内核族切换器`);
    // 合同 §8.1 / §8.3：概览的切换器在页头下的动作排，版本页的安装区；
    // 都不再塞进 .page-head —— 页头只留标题与 ⓘ。
    assert.equal(familySwitchInPageHead(source), 0, `${file} 的切换器不在页头`);
    const key = PAGE_FAMILY_KEYS[file];
    const script = scriptOf(source);
    assert.match(script, new RegExp(`const family = computed\\(\\(\\) => pageFamilies\\.${key}\\)`), `${file} 必须读自己的 pageFamilies.${key}`);
    assert.match(script, new RegExp(`selectPageFamily\\('${key}'`), `${file} 的切换必须只写自己的那一页`);
    assert.match(templateOf(source), /<FamilySwitch[^>]*:model-value="family"/, `${file} 的切换器必须绑本页选择`);
    assert.match(templateOf(source), /@update:model-value="pickFamily"/, `${file} 必须接收切换事件`);
  }
  // 公共页不出现：那些页的数据与内核无关，画一个切换器就是骗人。
  for (const [file, source] of Object.entries(publicPages)) {
    assert.equal(familySwitchMounts(source), 0, `${file} 是公共页，不许出现内核族切换器`);
  }
  // theme.css 里那条工作条的行高 token 与全局样式不许回来。
  assert.doesNotMatch(stripComments(themeCss), /--workspace-bar-height/, '只为那条 bar 定义的行高 token 应一并删掉');
  assert.doesNotMatch(stripComments(themeCss), /\.kernel-tab/, '旧工作条的全局样式不应回来');
  // 文件本身也不在了：留着它就还能被人 import 回去。
  assert.equal(existsSync(KERNEL_TABS_FILE), false, '内核族页签条必须整条删掉');
}

function assertFamilySwitchActions(source) {
  const tpl = templateOf(source);
  const script = scriptOf(source);
  // 受控组件：选中态读页面传入的 modelValue，点击只把 id 发回页面（每页各挑一次）。
  assert.match(tpl, /role="tablist"/, '切换器必须有 tablist 角色');
  assert.match(tpl, /role="tab"/, '每一项必须是 tab');
  assert.match(tpl, /:aria-selected="modelValue === item\.id"/, '选中态必须读页面传入的 modelValue');
  assert.match(script, /defineProps\(\{[\s\S]*modelValue:/, '切换器必须声明 modelValue');
  assert.match(script, /defineEmits\(\['update:modelValue'\]\)/, '切换器必须把选中值发回页面');
  assert.doesNotMatch(script, /instanceStore\.family\b/, '切换器不许再直接读全局族选择');
  // 点击必须把「所点击的那一项」的 id 发回页面：模板里传 item.id，发事件的
  // 那次调用收到一个形参（空调用等于不切内核）。
  const click = /@click="([^"]+)"/.exec(tpl);
  assert.ok(click, '切换器必须可点');
  assert.match(click[1], /item\.id/, '点击必须传所点击的那一项');
  const handler = /([A-Za-z_$][\w$]*)\(\s*item\.id\s*\)/.exec(click[1]);
  const emitted = /emit\('update:modelValue',\s*([A-Za-z_$][\w$]*)\)/.exec(script);
  const forwarded =
    Boolean(handler && emitted) &&
    new RegExp(`function\\s+${handler[1]}\\s*\\(\\s*${emitted[1]}\\s*\\)`).test(script);
  assert.ok(Boolean(handler) && forwarded, '点击传的族 id 必须原样发回页面');
}

// MiniMax 那一路是实验入口（接入计划的验收表还没跑完），切换器上要挂一枚徽记，
// 别让人把它当成已交付的内核。DSH 是已交付的那一路，不挂；它的品牌字样写全
// DeepSeek（2026-11-08 与 MiniMax 的手写体对应）。
function assertExperimentalBadge(switcher) {
  const script = scriptOf(switcher);
  assert.match(script, /id: 'mcode', label: 'MiniMax', experimental: true/, 'MiniMax 那一项必须标成实验入口');
  assert.match(script, /id: 'dsh', label: 'DeepSeek'/, 'DSH 那侧的文案是品牌词 DeepSeek');
  assert.doesNotMatch(script, /id: 'dsh', label: 'DeepSeek', experimental/, 'DSH 是已交付的内核，不挂实验徽记');
  assert.match(templateOf(switcher), /class="family-switch__badge"/, '实验徽记必须真的画出来');
}

test('顶部不再有内核族页签条；切换器只属于两个内核绑定页', () => {
  assertFamilySwitchPlacement(appVue, BOUND_PAGES, PUBLIC_PAGES);
  assertFamilySwitchActions(familySwitch);
});

test('内核族切换判据拒绝把页签条挂回顶部、把切换器塞进公共页或让它不带 id', () => {
  // 回退一：把内核族页签条挂回 App.vue 顶部。
  const back = appVue.replace('<main>', '<KernelTabs v-if="kernelTabsEnabled" />\n        <main>');
  assert.notEqual(back, appVue, '反向验证必须改到真实挂载点');
  assert.throws(
    () => assertFamilySwitchPlacement(back, BOUND_PAGES, PUBLIC_PAGES),
    /不许再挂内核族页签条/,
  );
  assert.throws(() => assertMainViewStructure(back), /第一个直接子节点/);

  // 回退二：把切换器塞进公共页（设置页）。
  const polluted = { ...PUBLIC_PAGES };
  polluted['ui/src/shell/SettingsPanel.vue'] = PUBLIC_PAGES['ui/src/shell/SettingsPanel.vue'].replace(
    '<div class="page-head">',
    '<div class="page-head"><FamilySwitch />',
  );
  assert.notEqual(
    polluted['ui/src/shell/SettingsPanel.vue'],
    PUBLIC_PAGES['ui/src/shell/SettingsPanel.vue'],
    '反向验证必须改到真实公共页',
  );
  assert.throws(
    () => assertFamilySwitchPlacement(appVue, BOUND_PAGES, polluted),
    /是公共页，不许出现内核族切换器/,
  );

  // 记忆也是公共页：恢复记忆页切换器必须触发同一条门禁。
  const memoryPolluted = { ...PUBLIC_PAGES };
  memoryPolluted['ui/src/memory/MemoryPanel.vue'] = PUBLIC_PAGES['ui/src/memory/MemoryPanel.vue'].replace(
    '<div class="page-head">', '<div class="page-head"><FamilySwitch />',
  );
  assert.notEqual(memoryPolluted['ui/src/memory/MemoryPanel.vue'], PUBLIC_PAGES['ui/src/memory/MemoryPanel.vue']);
  assert.throws(() => assertFamilySwitchPlacement(appVue, BOUND_PAGES, memoryPolluted), /是公共页，不许出现内核族切换器/);

  // 回退三：绑定页把切换器删了。
  const stripped = { ...BOUND_PAGES };
  stripped['ui/src/shell/OverviewPanel.vue'] = BOUND_PAGES['ui/src/shell/OverviewPanel.vue'].replace(
    /<FamilySwitch[^>]*\/>/,
    '',
  );
  assert.notEqual(
    stripped['ui/src/shell/OverviewPanel.vue'],
    BOUND_PAGES['ui/src/shell/OverviewPanel.vue'],
    '反向验证必须改到真实绑定页',
  );
  assert.throws(
    () => assertFamilySwitchPlacement(appVue, stripped, PUBLIC_PAGES),
    /必须带内核族切换器/,
  );

  // 回退四：点击不传所点击的那一项。
  const noTarget = familySwitch.replace('@click="pick(item.id)"', '@click="pick()"');
  assert.notEqual(noTarget, familySwitch, '反向验证必须改到真实点击动作');
  assert.throws(() => assertFamilySwitchActions(noTarget), /点击必须传所点击的那一项/);

  // 回退五：把切换器挂回 App.vue 顶部（页签条就是这么回来的）。
  const onTop = appVue.replace('<main>', '<FamilySwitch />\n        <main>');
  assert.notEqual(onTop, appVue, '反向验证必须改到真实挂载点');
  assert.throws(
    () => assertFamilySwitchPlacement(onTop, BOUND_PAGES, PUBLIC_PAGES),
    /切换器不许挂在 App\.vue 顶部/,
  );

  // 回退六：把切换器从页头下的动作排塞回页头里。
  const moved = BOUND_PAGES['ui/src/shell/OverviewPanel.vue']
    .replace(/^\s*<FamilySwitch[^>]*\/>\n/m, '')
    .replace('<div class="page-head">', '<div class="page-head"><FamilySwitch />');
  assert.notEqual(
    moved,
    BOUND_PAGES['ui/src/shell/OverviewPanel.vue'],
    '反向验证必须改到真实切换器',
  );
  assert.throws(
    () => assertFamilySwitchPlacement(appVue, { ...BOUND_PAGES, 'ui/src/shell/OverviewPanel.vue': moved }, PUBLIC_PAGES),
    /切换器不在页头/,
  );

  // 回退七：把一页的选择接到另一页的状态上——那就等于回到全局一份。
  const crossed = { ...BOUND_PAGES };
  crossed['ui/src/kernel/VersionsPanel.vue'] = BOUND_PAGES['ui/src/kernel/VersionsPanel.vue']
    .replace('pageFamilies.versions', 'pageFamilies.overview')
    .replace("selectPageFamily('versions'", "selectPageFamily('overview'");
  assert.notEqual(
    crossed['ui/src/kernel/VersionsPanel.vue'],
    BOUND_PAGES['ui/src/kernel/VersionsPanel.vue'],
    '反向验证必须改到真实页面选择',
  );
  assert.throws(
    () => assertFamilySwitchPlacement(appVue, crossed, PUBLIC_PAGES),
    /必须读自己的 pageFamilies\.versions/,
  );
});

test('MiniMax 那一项带实验徽记，DSH 不带', () => {
  assertExperimentalBadge(familySwitch);
  const noBadge = familySwitch.replace('class="family-switch__badge"', 'class="family-switch__nothing"');
  assert.notEqual(noBadge, familySwitch, '反向验证必须改到真实徽记类名');
  assert.throws(() => assertExperimentalBadge(noBadge), /实验徽记必须真的画出来/);
});

test('按内核族切换不改默认实例，运行状态与实例清单一个不少', () => {
  // 那条页签**从第一天起就是空操作**：它按 kernel_family 去重，而后端只定义了
  // `dsh` 一个族（`mcode` 在 paths.rs 里写着「将来的」）。一个族只画一个页签，
  // 它必然就是当前那个，点下去在 `defaultInstanceId === id` 那一步就 return
  // false 了。所以删掉它没有拿走任何**能用的**功能。
  //
  // 但 `setDefaultInstance` **不许跟着删**。先前的版本把它当死代码删了，
  // `ui/test/kernelSwitch.test.js` 当场变红——它不是「永远走不到的代码」，而是
  // 没有调用方的 API，那条测试钉着三条语义（读去重、陈旧列表不得冲掉切换结果、
  // 失败必释放 busy）。删函数就要连语义一起删，那是拿测试换行数。这条判据就是
  // 防止下一次「顺手清死代码」再犯一遍。
  assert.match(instanceJs, /export async function setDefaultInstance/);
  assert.match(instanceJs, /selectionRevision/, '陈旧列表冲不掉切换结果这条语义要留着');
  // 但界面上确实没有入口了：没有任何模板再 import 它。
  const callers = srcScriptFiles().filter(
    (file) => file.endsWith('.vue') && readFileSync(file, 'utf8').includes('setDefaultInstance')
  );
  assert.deepEqual(callers, [], '还有模板在调 setDefaultInstance，工作条没删干净');
  // —— 运行状态与实例清单仍在：概览页状态胶囊读同一个 `store.view.kernel`，
  // 实例清单仍由 App.vue 启动时加载（插件页那块身份说明已随块头一起删除）。
  assert.match(overview, /class="status-pill"/);
  assert.match(stripComments(themeCss), /^\.status-pill \{/m);
  assert.match(readFileSync('ui/src/App.vue', 'utf8'), /loadInstances\(\)/);
  const pluginsPanel = readFileSync('ui/src/plugins/PluginsPanel.vue', 'utf8');
  assert.doesNotMatch(pluginsPanel, /currentInstanceLabel|builtinSectionTip/);
});

// --- 侧栏字号与图标放大（2026-10-07 用户要求，覆盖设计稿）--------------------
//
// 用户指着一张侧栏截图说「放大字体、icon」。设计稿 draft 509-524 行给的是
// `font-size: var(--fs-5)` / `gap: 11px`，实现此前照抄；现在整体抬一档。
//
// 这几条钉的是**层叠后的生效值**，不是原始子串：`.nav-item` 是全局类，
// `.sidebar.is-collapsed .nav-item` 会在收起态再叠一条 padding，两个状态下
// 的行高必须分别核对。
test('侧栏菜单：展开与收起都用图标认项，两套主题共用 11.5px 字号', () => {
  // 2026-11-02 用户要求：展开态和收起态都要有明确图标，去掉 01/02 那种编号表达。
  assert.equal(effectiveDeclaration(['nav-item'], RULES, 'font-size'), 'var(--fs-5)');
  assert.equal(effectiveDeclaration(['nav-item'], RULES, 'gap'), '10px');
  // 侧栏分组标签的**基线**必须读 --fs-2。不能走 effectiveDeclaration：
  // `windows-text-rendering.css` 给实验档加了一条限定在 11px 的覆盖（12px 会退回
  // 灰度抗锯齿），层叠工具会把那条算成生效值，判据就看不到基线读的是 token。
  const baseCss = stripComments(themeCss);
  const sectionLabel = baseCss.match(/\.sidebar__section-label \{([^}]*)\}/);
  assert.ok(sectionLabel, '找不到 `.sidebar__section-label` 规则');
  assert.match(sectionLabel[1], /font-size:\s*var\(--fs-2\)/);
  assert.match(sectionLabel[1], /letter-spacing:\s*0\.14em/);
  const navItem = baseCss.match(/\n\.nav-item \{([^}]*)\}/)[1];
  assert.match(navItem, /font-size:\s*var\(--fs-5\)/);
  assert.match(navItem, /border-inline:\s*1px solid transparent/);
  // 编号索引整条删掉：`::before` 与计数器任一个回来都说明还想画序号。
  assert.doesNotMatch(baseCss, /\.nav-item::before/);
  assert.doesNotMatch(baseCss, /navnum/);

  // 图标这条**不能走 effectiveDeclaration**。它只认主语 token，祖先条件一概
  // 忽略，于是 `.btn-row .el-button .el-icon { font-size: var(--fs-8) }`（特异度 300）
  // 会被算成「`.el-icon` 的生效值」并赢过 `.nav-item > .el-icon`（200）——
  // 判据于是**因为错误的原因而绿**：图标那条规则改成什么，它都答 17px。
  // 这条是反向验逼出来的，所以直接读规则文本。
  const css = stripComments(themeCss);
  const icon = css.match(/\.nav-item > \.el-icon \{([^}]*)\}/);
  assert.ok(icon, '找不到 `.nav-item > .el-icon` 规则：图标会退回继承字号，等于没被单独放大');
  assert.match(icon[1], /font-size: var\(--fs-8\)/);
  // 收起态只剩图标认项，2026-11-30 用户要求再放大一档（17 → 20px）。
  const collapsedIcon = css.match(/\.sidebar\.is-collapsed \.nav-item > \.el-icon \{([^}]*)\}/);
  assert.ok(collapsedIcon, '找不到收起态图标规则：收起后仍要靠图标认项');
  assert.match(collapsedIcon[1], /font-size: var\(--fs-10\)/);
  assert.doesNotMatch(icon[1], /display:\s*none/, '图标在展开态就要显示，不能只留给收起态');
  assert.doesNotMatch(icon[1], /inherit/, '必须是显式像素值，写 inherit 等于没放大');
});

test('侧栏放大后，收起态与底部工具区都跟着调', () => {
  // 收起态内容盒只有 64 − 16 = 48px，行高必须另算。
  assert.equal(
    effectiveDeclaration(['sidebar', 'is-collapsed', 'nav-item'], RULES, 'padding'),
    '8px 0'
  );
  // 底部工具区跟着抬一档：15px 的菜单压着 11px 的版本号会显得头重脚轻。
  assert.equal(effectiveDeclaration(['sidebar__footer'], RULES, 'font-size'), 'var(--fs-5)');
  // 侧栏 157px（2026-10-25 标注收窄）仍放得下最长的一项（「内核版本」四字，~108px）。
  assert.equal(effectiveDeclaration(['sidebar'], RULES, 'width'), 'var(--sidebar-width)');
});

test('侧栏角标：展开时显示数字，手动收起和窄窗口时悬在右上角', () => {
  const css = stripComments(themeCss);
  const expanded = css.match(/@media \(min-width: 900px\) \{\s*\.sidebar:not\(\.is-collapsed\) \.nav-item__badge \{([^}]*)\}/);
  assert.ok(expanded, '数字角标只在宽窗展开态参与行布局');
  assert.match(expanded[1], /position: static/);
  assert.match(expanded[1], /min-width: 20px/);
  assert.match(expanded[1], /height: 20px/);
  assert.match(expanded[1], /font-size: var\(--fs-5\)/);
  const collapsed = css.match(/^\.nav-item__badge \{([^}]*)\}/m);
  assert.ok(collapsed, '手动收起与窄窗共用默认的圆点角标');
  assert.match(collapsed[1], /position: absolute/);
  assert.match(collapsed[1], /min-width: 8px/);
});

// --- 功能块标题整体放大（2026-10-07 用户要求，覆盖设计稿）--------------------
//
// 用户说「所有功能块的 title 字体大小都需要放大」。设计稿 draft 1975 行给的
// `.card-title` 是 13px，实现此前是 14px——在 1040 宽的窗口里，一个块的边界
// 正是靠标题建立的，字太小等于没有块。
//
// 这几条钉的是**每一层标题各自的生效值**：页面标题、块标题（h2）、块内小标题
// （h3）、行式条目标题、诊断层的两种标题，以及标题旁的 ⓘ。ⓘ 必须一起长——
// 留在 14px 会读成「一个更小的另一个元素」，而不是「这个标题的补充说明」。
test('功能块标题按设计 token 规范：两套主题共用块标题 15px/宋体、页标题 31px', () => {
  // `.card h2` / `.card h3` **不能走 effectiveDeclaration**：它们的主语是**裸
  // 标签** `h2` / `h3`，全仓有十来条同主语的规则（`.migration header h2` 特异度
  // 102 直接盖过 `.card h2` 的 101，`.callout-body h3` / `.step-body h3` 等同
  // 特异度但源码在后，靠 `>=` 决胜又轮番抢走）。问出来的会是别的规则的值——
  // 与 `el-icon` 那次同一个坑的另一个变体。这两条读规则文本。
  const css = stripComments(themeCss);
  // 2026-10-08 起这两条读的是档位 token 而不是字面量：六个面板共用一份，
  // 「块标题该多大」这件事只在一个地方说了算。
  assert.match(css.match(/\.card h2 \{([^}]*)\}/)[1], /font-size: var\(--fs-block-heading\)/);
  assert.match(css.match(/\.card h2 \{([^}]*)\}/)[1], /font-family: var\(--font-serif\)/);
  assert.match(css.match(/\.card h3 \{([^}]*)\}/)[1], /font-size: var\(--fs-subtitle\)/);
  assert.equal(tokenValue('--fs-block-heading'), 'var(--fs-6)');
  assert.equal(tokenValue('--fs-subtitle'), 'var(--fs-6)');
  assert.equal(effectiveDeclaration(['page-title'], RULES, 'font-size'), 'var(--fs-page-title)');
  // 规范 §2 给卡片标题的字重是 600。16px 配 700 会比稿子重一档，判据钉的是
  // **生效值**：这条必须读 `.card h2` 的规则文本（主语是裸标签，走
  // effectiveDeclaration 会问到别的规则上，见本用例上方的说明）。
  assert.match(css.match(/\.card h2 \{([^}]*)\}/)[1], /font-weight: 600/);
  // 「环境回退与诊断」那张卡的四个行式条目走 `.page-list-title`，也得跟上。
  assert.equal(
    effectiveDeclaration(['page-list-title'], RULES, 'font-size'),
    'var(--fs-subtitle)',
  );
  assert.equal(effectiveDeclaration(['card-info-icon'], RULES, 'font-size'), 'var(--fs-tip-icon)');
});

test('CSS 注释里不许出现字面的块注释记号（注释不嵌套，会提前截断吃掉下一条规则）', () => {
  // 第一版把「`//` 与块注释」这句写进 diagnostics.css 的注释时带了字面的
  // 「斜杠星号」记号——CSS 注释不嵌套，那个收尾符把注释提前截断，余下文本
  // 与紧随其后的规则选择器并成一条非法选择器，**被浏览器整条丢弃**：
  // 规则文本还在产物里（构建器比浏览器宽容），text 级判据全绿，
  // 是 headless 实测 computed style 才现形的（position 没生效、线画到了别处）。
  // 判据因此按浏览器的语义扫：每个注释的内容里不许再出现块注释的开头记号。
  const files = [...readdirSync(SRC, { recursive: true, withFileTypes: true })]
    .filter((e) => e.isFile() && (e.name.endsWith('.css') || e.name.endsWith('.vue')))
    .map((e) => [`${(e.parentPath ?? e.path)}/${e.name}`.replace(/\\/g, '/'), readFileSync(resolve(SRC, e.parentPath ?? e.path, e.name), 'utf8')]);
  const bad = [];
  for (const [name, text] of files) {
    const scopes = name.endsWith('.css')
      ? [text]
      : [...text.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map((m) => m[1]);
    for (const scope of scopes) {
      for (const m of scope.matchAll(/\/\*[\s\S]*?\*\//g)) {
        if (m[0].slice(2, -2).includes('/*')) bad.push(`  ${name}：「${m[0].replace(/\s+/g, ' ').slice(0, 46)}…」`);
      }
    }
  }
  assert.deepEqual(bad, [], [
    '这些 CSS 注释的内容里写着字面的块注释记号——注释不嵌套，第一个收尾符会',
    '提前截断注释，余下文本会并进下一条规则的选择器，整条规则被浏览器丢弃',
    '（产物里有、浏览器里没有，text 级判据全绿）。要指称注释语法请用文字描述。',
    '',
    ...bad,
  ].join('\n'));
});

test('诊断层的两种块标题也跟着放大', () => {
  // 系统健康 / 最近操作 / 事故 / 预检这几张卡住在 `diagnostics.css` 的
  // `.diag-card` 家族里，不在 `.card h2 / h3` 的管辖范围内——只改 theme.css
  // 会让概览页放大了、诊断层没放大，同屏两档。
  //
  // **基线仍是 15px，控制塔那三张才是 17px**：`.diag-card__title` 在 5 个独立
  // 诊断窗口里也在用，那几页不在用户点名的范围内。
  // **注意 `effectiveDeclaration` 看不见祖先条件**（本仓反复栽在这上面）：
  // `.diag-card--tower .diag-card__title` 的主语同样是 `.diag-card__title` 且
  // 特异度更高，所以这一条**问到的已经是 --tower 那条**、基线那条问不到。
  // 15px 那条因此改由下面这行从规则原文直接断言，两边都守住。
  assert.equal(effectiveDeclaration(['diagnosis__title'], RULES, 'font-size'), 'var(--fs-8)');
  const diagCss = readFileSync('ui/src/diagnostics/diagnostics.css', 'utf8');
  const base = /\.diag-card__title\s*\{([^}]*)\}/.exec(diagCss);
  assert.ok(base, 'diagnostics.css 里要有 .diag-card__title 基线规则');
  assert.match(base[1], /font-size:\s*var\(--fs-block-heading\);/, '基线块标题读共享档位');
  assert.match(
    diagCss,
    /\.diag-card--tower \.diag-card__title\s*\{[^}]*font-size:\s*var\(--fs-block-heading\);/s,
    '概览这一屏的块标题要与「当前内核」齐平',
  );
});

test('全仓没有低于 15px 的块标题（h2 / h3）', () => {
  // 单点断言只能守住改过的那几条。这条扫全表：`.card h2` 这种「一个裸标签被
  // 全仓复用」的形状，逐个断言必然漏——2026-10-07 那批 `.callout-body h3` /
  // `.step-body h3` / `.disk-usage h2` 全是这么漏掉的，它们的字号直接决定
  // 那一屏的层级，所以用「全表没有更小的」这条一网打尽。
  const tooSmall = [];
  for (const rule of RULES) {
    const subject = rule.selector;
    const tags = subjectTokens(subject);
    if (!tags.has('h2') && !tags.has('h3')) continue;
    const value = (rule.body.match(/font-size:\s*([^;}]+)/) || [])[1];
    if (value === undefined) continue;
    const px = parseFloat(value);
    if (Number.isFinite(px) && px < 15) tooSmall.push(`${subject} → ${value.trim()}`);
  }
  assert.deepEqual(tooSmall, [], `还有块标题小于 15px：\n${tooSmall.join('\n')}`);
});

// --- 弹窗与浮层的主题适配（2026-10-08）---------------------------------------
//
// 用户拿一张浅色主题下的进度浮层截图说「这类弹窗还是没有适配主题，注意统一
// 调整」。根因不是样式没写，是**四处浮层底色写死了深色主题的值**：
// `.progress-body` / `.el-dialog` 都是 `#0d1428`（暗色主题的 `--surface`），
// 于是浅色用户看到一块黑板子配深灰字，而同一屏上 `.el-overlay` 的遮罩又
// 是 Element Plus 浅色默认的 `rgba(255,255,255,.9)`——一层九成白。
// 同一个遮罩在两套主题里明暗相反，这正是「没适配」最显眼的一半。
//
// 下面这组判据钉的是**不变量**而不是当前那几行：只要再出现一处写死的浮层底色
// 或新造一个遮罩值，它就转红。

/** 四块浮层：壳自己画的三块 + Element Plus 的 dialog。`background` 这一列是它们
 *  唯一的底色来源——有一处改回字面量（`#0d1428` / `#fff` /
 *  `var(--el-bg-color, …)`）就等于退回 2026-10-08 之前那个状态。
 *  `.el-message` / `.el-message-box` 的底色由库的 `--el-bg-color-overlay` 提供，
 *  那个变量两套主题都已经覆写过，不需要在这里再钉一遍。 */
const OVERLAY_SURFACES = [
  ['.progress-body', 'shell/ProgressOverlay.vue'],
  ['.debug-panel', 'shell/DebugPanel.vue'],
  ['.render-error-fallback', 'App.vue'],
  ['.el-overlay-dialog .el-dialog', null],
];

test('四块浮层的底色都走 --surface-raised，没有一处写死深色', () => {
  for (const [selector, where] of OVERLAY_SURFACES) {
    // 传类集合而不是选择器串：`have.has('progress-body')` 与 `have.has('.progress-body')`
    // 不是一回事，后者会让工具一条规则都匹配不上、安静地答 null。
    const value = effectiveDeclaration(subjectTokens(selector), RULES, 'background');
    // `.el-dialog` 的底色走的是自定义属性而不是 `background`，工具取不到，
    // 单独放行（下面一条判据专门盯它）。
    if (selector.startsWith('.el-')) {
      assert.ok(value === null || value === 'var(--surface-raised)', `${selector} 的底色是 ${value}`);
      continue;
    }
    assert.equal(value, 'var(--surface-raised)', `${selector}（${where}）的底色不是 --surface-raised`);
  }
  // `.el-dialog` 的底色是 `--el-dialog-bg-color`，**必须声明在元素自身**：
  // 库在 `.el-dialog` 规则里就写了同名自定义属性，写到 `:root` 上会被它赢掉，
  // 症状是「规则看着在，弹窗底色不变」。这条钉住选择器本身。
  const css = stripComments(themeCss);
  assert.match(css, /\.el-overlay-dialog \.el-dialog\s*\{[^}]*--el-dialog-bg-color: var\(--surface-raised\)/);
  // 写死的那一档也要一并钉住，免得换个色值再回来。
  assert.doesNotMatch(css, /#0d1428/, '生产样式里不该再出现写死的深色浮层底色');
});

test('遮罩只有一个来源，且浅色主题下不是 Element Plus 那层九成白', () => {
  // `.el-overlay`（`el-dialog` / `el-message-box` 那一层）与壳自己的
  // `.progress-overlay` 必须读同一个变量，否则两套主题下两个遮罩各调各的。
  assert.equal(
    effectiveDeclaration(subjectTokens('.progress-overlay'), RULES, 'background'),
    'var(--el-mask-color)'
  );

  // Element Plus 在**浅色**下的默认是 `rgba(255,255,255,.9)`，暗色下是 `#000c`：
  // 同一个遮罩在两套主题里明暗相反。`:root` 必须把它拉成深色半透明。
  const darkStart = themeCss.indexOf('\nhtml.dark {');
  const light = themeCss.slice(0, darkStart);
  const dark = themeCss.slice(darkStart);
  const mask = /--el-mask-color:\s*([^;]+);/.exec(light);
  assert.ok(mask, ':root 缺 --el-mask-color（浅色下会落回库的 rgba(255,255,255,.9)）');
  assert.match(mask[1], /^rgba\(\s*\d+\s*,\s*\d+\s*,\s*\d+\s*,/, `浅色遮罩要是不透明就没有层次：${mask[1]}`);
  assert.match(dark, /--el-mask-color:\s*[^;]+;/, 'html.dark 缺 --el-mask-color');
});

test('进度浮层第一帧就是最终高度，日志多起来不再顶着它长高', () => {
  // 2026-10-15 用户报「弹窗直接显示弹出窗口高度的最大高度，而不是由内部内容
  // 一点点的撑开高度」：`.progress-body` 当时只有 `max-height: 84vh`（那是**上限**
  // 不是高度），日志区自己又压着 `max-height: 46vh`，于是第一帧是个只有一行阶段
  // 文案的小盒子，随后每条 pnpm 输出把它顶高一截，用户在眼前看着弹窗长个儿。
  //
  // 三件事一起成立才修得掉，缺一件症状就回来，所以分三头钉：
  //   ① 外框高度是**确定值**，并且不能再留一条 max-height 让人当"上限"改回去；
  //   ② 日志区**吃满剩下的那一份**——`flex` 加 `min-height: 0`（flex 子项的收缩
  //      下限默认是 auto 即内容高度，少这一条日志一多就把父级顶破）；
  //   ③ 日志区在模板里**无条件存在**，空的时候给占位：固定高度配 `v-if` 会在
  //      第一帧留出一块空白。
  const body = subjectTokens('.progress-body');
  const height = effectiveDeclaration(body, RULES, 'height');
  assert.match(String(height), /^[\d.]+vh$/, `浮层高度必须是确定的一档，现在是 ${height}`);
  assert.equal(
    effectiveDeclaration(body, RULES, 'max-height'),
    null,
    '高度已是确定值，还留着 max-height 说明又把它当成"上限"了'
  );

  const log = subjectTokens('.install-log');
  assert.equal(effectiveDeclaration(log, RULES, 'flex'), '1 1 auto', '日志区要占满剩余空间');
  assert.equal(effectiveDeclaration(log, RULES, 'min-height'), '0', '没有这条，日志一多就顶破浮层');

  const tpl = templateOf(readFileSync(resolve(SRC, 'shell/ProgressOverlay.vue'), 'utf8'));
  const box = tpl.match(/<div[^>]*class="install-log"[^>]*>/);
  assert.ok(box, '进度浮层里找不到日志区');
  assert.doesNotMatch(box[0], /\bv-if\b/, '日志区要无条件渲染——它那块地方是第一帧就留好的');
  // 占位走全局 `.muted`（全仓 23 处「次要文字」用的就是它），本地类只管归零
  // 段落外边距（有 gap 的容器里块不带外边距），所以这里比的是「带着 muted 的
  // 占位」而不是某个确切写法。
  assert.match(
    tpl,
    /<p[^>]*class="muted install-log-empty"[^>]*>/,
    '空日志区要有一句占位（且是次要文字色），不能留一块空白'
  );
  assert.equal(
    effectiveDeclaration(subjectTokens('.install-log-empty'), RULES, 'margin'),
    '0',
    '占位段落要显式归零外边距，浮层的间距由容器的 gap 给'
  );
});

test('生产 CSS / Vue 里不再引用已改名的旧 token', () => {
  // `var(--muted, 兜底值)` 是这一类里最阴的一种：token 已改名，兜底值是近白，
  // 浅色主题下**整条声明看着还在**（CSS 不会报错），元素只是退回浏览器默认色
  // 或读那个近白——`--text-muted` 那种「次要文字」在浅底上直接消失。
  // 2026-10-08 修掉的 9 处：theme.css 三处、MigrationPrompt 五处、
  // PrecheckDialog 与 SnapshotRestoreDialog 各一处。
  const renamed = /var\(\s*--(?:muted|text-dim|text-dim2|warn|good|bad|surface-soft|card|bg)\b/;
  const files = [themeCss, ...srcScriptFiles().map((p) => readFileSync(p, 'utf8'))];
  const hits = [];
  for (const text of files) {
    const hit = renamed.exec(stripComments(text));
    if (hit) hits.push(`${hit[0]}`);
  }
  assert.deepEqual(hits, [], `还有已改名的 token：${[...new Set(hits)].join('、')}`);
});

// --- 彩色按钮的文字必须两套主题都读得清（2026-10-08）------------------------
//
// 用户拿浅色主题下的概览页截图说「亮色模式下，这个『官网网页版』，文字颜色不清晰」。
// 根因与上一组同类但低一层：**文字色**写死了「为深色底调的淡彩」——薄荷绿
// `#6ee7b7` 在白卡上只有 1.52:1、hover 的 `#a7f3d0` 只有 1.28:1（正文门槛 4.5:1），
// 关闭态的 `#f87171` 也只有 2.77:1。Tailwind 的 emerald-300 / red-400 那一档
// 在深色底上舒服，在浅色底上等于「没有颜色」。
//
// 这类值的特征是**只在一套主题下成立**：它们在暗色下看着是对的，所以任何只测
// 暗色的检查都抓不到。判据因此钉的是「读 token」而不是「等于某个色值」。
//
// 上一条（官网页签窗）与下面这条（更新行 / 次级按钮）是同一轮的两个截图问题，
// 放在一起是因为它们都出自「概览页 + 官网页签窗」这一轮实机走查。

test('官网页签栏跟随宿主原生外观，浅色下品牌字换可读 token', () => {
  const main = readFileSync('ui/src/main.js', 'utf8');
  // 2026-11-29 改：会话嵌入后内容页签是主窗子 WebView，原生外观随面板；条带
  // 固定 system 才能和内容页同源（订阅 localStorage 广播反而会与内容页脱节）。
  assert.doesNotMatch(main, /setThemeValue\('dark'\)/, '页签栏不再钉死深色');
  assert.match(main, /if \(isChatStrip\) setThemeValue\('system'\);/);
  assert.match(main, /if \(!isChatStrip\) followThemeBroadcast\(\);/);
  assert.doesNotMatch(main, /^\s*followThemeBroadcast\(\);/m, '页签栏不订阅 localStorage 广播');
  const strip = readFileSync('ui/src/official-chat/OfficialChatTabs.vue', 'utf8');
  // 浅色底上后端下发的深色档品牌色不一定可读（ChatGPT 是白色），换现有 token。
  assert.match(strip, /resolvedTheme\.value === 'light'/);
  for (const token of ['--brand-deepseek-text', '--experimental', '--text']) {
    assert.ok(strip.includes(`var(${token})`), `浅色品牌字缺少 ${token}`);
  }
  // 条带自己仍不许写死十六进制——颜色事实源在后端与 theme.css。
  assert.doesNotMatch(strip, /#[0-9a-f]{3,8}\b/i);
});

test('更新提示与它的动作同行，三枚次级按钮收小到放得下', () => {
  const ov = readFileSync('ui/src/shell/OverviewPanel.vue', 'utf8');
  // ① alert 与按钮此前是两个兄弟节点（alert 占满一行、按钮掉到下一行）。判据查的是
  // **同属一个 `.update-banner`**——光看模板里有两个元素，查不出它们是不是同行。
  const banner = /<div v-if="store\.shellUpdateVersion" class="update-banner">([\s\S]*?)<\/div>/.exec(
    stripComments(ov),
  );
  assert.ok(banner, '应有 .update-banner 包裹更新提示与按钮');
  assert.match(banner[1], /<el-alert/);
  assert.match(banner[1], /更新并重启/);
  const scoped = stripComments(scopedStyle(ov));
  assert.match(scoped, /\.update-banner \{[^}]*display: flex;/);
  assert.match(scoped, /\.update-banner :deep\(\.el-alert\) \{[^}]*flex: 1;/);
  // 且**不再**有一处独立的 `.btn-row` 只装这一个按钮——那正是掉到下一行的原因。
  assert.doesNotMatch(
    stripComments(ov),
    /<div v-if="store\.shellUpdateVersion" class="btn-row">/,
    '更新按钮不该再单独占一行',
  );

  // ② 次级按钮（工作台窗口 / 官网网页版窗口，2026-10-15 起是三枚里的两枚）全出现时
  // 挤在一起。三处都收：内边距、字号、以及**图标**——全局 `.btn-row .el-button .el-icon`
  // 那条 17px 是给卡头动作按钮定的，落在 11.5px 的字上就过大。
  const css = stripComments(themeCss);
  const sub = /\.btn-sub \{([^}]*)\}/.exec(css);
  assert.ok(sub, '应能找到 .btn-sub');
  assert.match(sub[1], /padding:\s*0 9px;/);
  assert.match(sub[1], /font-size:\s*var\(--fs-5\);/);
  assert.match(css, /\.btn-row \.btn-sub \.el-icon \{[^}]*font-size:\s*var\(--fs-5\)/);
  // 图标那条必须比 `.btn-row .el-button .el-icon` **更晚**——两者同为 (0,3,0)，
  // 靠源码顺序决胜，选择器少一层就等于没写（0,2,0 会输给 0,3,0）。
  assert.ok(
    css.indexOf('.btn-row .btn-sub .el-icon') > css.indexOf('.btn-row .el-button .el-icon'),
    '13px 的图标规则必须排在 17px 那条之后',
  );
});

/** 会以语义色显示文字、且浮在卡片上的按钮 / 徽章。取值是「静止态的那条规则」，
 *  hover / 焦点档由下面一条单独钉——只钉静止态的话，把 hover 换回淡粉照样绿。 */
const COLORED_CONTROLS = [
  ['btn-chat', 'el-button', '--success'],
  ['btn-danger', 'el-button', '--danger'],
  ['entity-mode', 'el-button', null], // is-link 修饰，见下一条
];

test('彩色按钮的文字走语义 token，不再是只在一套主题下成立的淡彩', () => {
  const css = stripComments(themeCss);
  for (const [cls, tag, token] of COLORED_CONTROLS) {
    if (!token) continue;
    const value = effectiveDeclaration(subjectTokens(`.${cls}.${tag}`), RULES, 'color');
    assert.equal(value, `var(${token})`, `.${cls} 的文字色是 ${value}，应当是 var(${token})`);
  }
  // 插件页「链接」模式徽章是同一处缺陷的另一个落点（emerald-400，白底 1.7:1）。
  const link = effectiveDeclaration(
    ['el-button', 'entity-mode', 'is-link'],
    RULES,
    'color',
    { pseudo: null }
  );
  assert.equal(link, 'var(--success)', `「链接」徽章的文字色是 ${link}`);

  // 这一族色值（emerald / red 的 300-400 档）在浅色主题下全部不达标，
  // 钉住它们不再出现——注释里仍允许写，那是当年为什么选它们的解释。
  for (const pastel of ['#6ee7b7', '#a7f3d0', '#f87171', '#fca5a5', '#34d399']) {
    assert.doesNotMatch(css, new RegExp(pastel, 'i'), `${pastel} 是深色底专用色，浅色主题下不达标`);
  }
});

test('语义色的「更强调一档」两套主题都定义了', () => {
  // `--success-strong` / `--danger-strong` 是按钮 hover 与焦点态的落点：浅色下
  // 更深、暗色下更亮。**只在一套里定义的话**，另一套下那条声明整条失效，hover
  // 静默退回静止色——不报错、也看不出来，直到用户把鼠标放上去才发现「hover 没反应」。
  const darkStart = themeCss.indexOf('\nhtml.dark {');
  const light = themeCss.slice(0, darkStart);
  const dark = themeCss.slice(darkStart);
  for (const token of ['--success-strong', '--danger-strong', '--success-fill']) {
    assert.match(light, new RegExp(`${token}:\\s*[^;]+;`), `${token} 缺浅色定义`);
    assert.match(dark, new RegExp(`${token}:\\s*[^;]+;`), `${token} 缺暗色定义`);
  }
  // hover 档确实读的是 strong 档而不是又一遍静止色。
  const css = stripComments(themeCss);
  assert.match(
    css,
    /\.btn-chat\.el-button:not\(:active\):hover,\s*\.btn-chat\.el-button:not\(:active\):focus-visible\s*\{\s*color: var\(--success-strong\)/,
    '.btn-chat 的 hover / 焦点态必须落到 --success-strong，且按下时不生效'
  );
  assert.match(
    css,
    /\.btn-danger\.el-button:not\(:active\):hover,\s*\.btn-danger\.el-button:not\(:active\):focus-visible\s*\{\s*color: var\(--danger-strong\)/,
    '.btn-danger 的 hover / 焦点态必须落到 --danger-strong，且按下时不生效'
  );
  // 条件写进 hover 选择器（`:not(:active)`），而不是另起一条 `:active` 把颜色
  // 打回去——后者每多一个状态就要再抄一条，且全靠源码顺序决胜。
  assert.doesNotMatch(css, /\.btn-(?:chat|danger)\.el-button:active/);
});

test('彩色按钮不再单列 .el-icon 选择器（Element Plus 的图标本来就继承）', () => {
  // `.el-icon` 是 `--color: inherit` + `color: var(--color)`，图标跟着按钮走。
  // 历史上每条按钮规则都把 `.el-icon` 重抄一遍（`.btn-chat` / `.btn-danger` 各四处），
  // 纯冗余，而且**抄漏一处就只染到一半**：图标与文字不同色时看起来像渲染错位。
  const css = stripComments(themeCss);
  assert.doesNotMatch(css, /\.btn-(?:chat|danger)\.el-button[^\n]*\.el-icon/);
});

test('安装面板的维护说明收进 ⓘ tooltip：界面只留输入与动作', () => {
  // 用户 2026-10-31：描述性文本能做成 tooltip 的都收起来，不要在界面铺很多文字。
  // 安装区只保留输入框 placeholder 与按钮文案；同步、检查更新的范围在 ⓘ 里。
  const tpl = templateOf(pluginsPanel);
  assert.match(pluginsPanel, /const installActionsTip =/);
  assert.match(tpl, /:content="installActionsTip"/);
  assert.doesNotMatch(pluginsPanel, /installPanelTip|plugin-install-heading|plugin-install-title/);
  // 触发元素要可聚焦且带同一个可访问名（hover-only 的信息对键盘用户不存在）。
  assert.match(tpl, /:aria-label="installActionsTip"[^>]*tabindex="0"/);
  // 旧的常驻说明节点必须删干净，别留着「已经收进 tooltip 了还画一遍」。
  const scoped = stripComments(scopedStyle(pluginsPanel));
  for (const selector of [
    '.plugin-install-source',
    '.plugin-install-desc',
    '.plugin-install-hint',
    '.plugin-install-scope',
    '.plugin-install-heading',
    '.plugin-install-title',
    '.precheck-toggle-label',
  ]) {
    assert.ok(!scoped.includes(selector), `安装面板仍残留 ${selector} 样式`);
  }
  assert.doesNotMatch(tpl, /class="precheck-toggle-label"/);
});

function assertMainViewStructure(app) {
  const root = parse(app).descriptor.template.ast;
  const views = astFindAll(root, (node) => node.tag === 'div' && astHasClass(node, 'main-view'));
  assert.equal(views.length, 1, '必须只有一个主区域外壳');
  const children = views[0].children.filter((node) => node.type === 1);
  // 顶部那条内核族页签条删了之后，主区域里只剩正文；底部 slogan 是唯一允许的
  // 第二个直接子级（它绝对定位、不参与滚动）。多出别的子级，就说明有人又把
  // 页面级的东西挂回了这里。
  assert.deepEqual(children.map((node) => node.tag), ['main', 'StartupSloganTagline'],
    'main 必须是 .main-view 的第一个直接子节点，后面只允许 slogan 层');
}

test('主区域底部渐隐：滚动内容在窗口下缘不再被硬切', () => {
  // 2026-11-01 用户反馈：纵向滚动页面在底部附近时，卡片被窗口下缘直接切断，
  // 缺少边缘感。做法是在 main 的下缘盖一层渐隐：不 mask main 本身（会连
  // 滚动条一起隐掉），也不放在 main 里（绝对定位会跟着内容滚）。
  // 判据钉三件：外壳在、渐隐宽度 = **实际生效的** main 底部内边距、终点是画布色
  // （--canvas 与 --window 同值，所以静止/滚到底时这层看不出存在）。
  const app = readFileSync('ui/src/App.vue', 'utf8');
  assertMainViewStructure(app);
  // 后一条 `.main-view > main` 覆盖了早先的 `main` 规则；判据读实际生效的那条，
  // 不能拿被覆盖的旧 padding 当基准（否则渐隐比底部内边距窄 2px 也照样绿）。
  const main = ruleBlocks(themeCss).find((rule) => rule.selector === '.main-view > main');
  assert.ok(main, 'theme.css 里必须能找到 .main-view > main 规则');
  const pad = /padding:\s*20px 24px (\d+)px/u.exec(main.body);
  assert.ok(pad, '.main-view > main 的 padding 缩写变了；渐隐带宽要与底部内边距同值，先更新这条判据');
  const fade = ruleBlocks(themeCss).find((rule) => rule.selector === '.main-view::after');
  assert.ok(fade, '缺少 .main-view::after（主区域底部渐隐层）');
  const height = /height:\s*(\d+)px/u.exec(fade.body);
  assert.ok(height, '.main-view::after 必须有明确的 height');
  assert.equal(
    height[1],
    pad[1],
    '渐隐带宽必须等于 main 的 padding-bottom：大了会削掉最后一张卡，小了留下硬切边',
  );
  assert.match(
    fade.body,
    /background:\s*linear-gradient\(to bottom, transparent, var\(--canvas\)\)/u,
    '渐隐终点必须是画布色（与 --window 同值，静止/滚到底时看不出这层）',
  );
  assert.match(fade.body, /pointer-events:\s*none/u, '渐隐层不许挡点击');
});

test('主区域结构判据拒绝 main 被包进额外容器', () => {
  const changed = appVue.replace('<main>', '<div><main>').replace('</main>', '</main></div>');
  assert.notEqual(changed, appVue, '反向验证必须改到主区域模板');
  assert.throws(() => assertMainViewStructure(changed), /main 必须是 \.main-view 的第一个直接子节点/);
});
