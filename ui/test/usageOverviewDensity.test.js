// 「模型用量」副窗里**用户点名的那块区域**（「外部工具」页签行 + 概览瓦片
// + 活跃热力图）的高度预算。
//
// 2026-10-25 用户反馈「UI 太松散了，纵向空间占用有点多」。这一轮把这一块从
// **191.5px** 压到 **133.0px**（省 58.5px，-30.5%），本文件把压缩它的每一条杠杆
// 钉成判据：下一次有人「顺手把 padding 加回去」时，这里立刻红。
// 2026-12-06 起外部工具从三个勾选框改成三个页签，页签行仍按紧凑档排。
//
// 口径（两条，别改）：
//   1. 每条杠杆读**层叠后的生效值**（effectiveDeclaration），不读源码子串——
//      别的规则再写一条就能把它盖回去，而那正是当初出事的地方。
//   2. 几何读数来自**真实渲染**（真实组件 + 真实 CSS + 桩数据，容器复刻真机
//      760×800 = `USAGE_VIEWER_SIZE`），不是肉眼估的。桩数据只用于几何，不参与
//      任何结论。
//
// 各条杠杆值多少（2026-10-25 真机几何实测，改前 → 改后）：
//   外部工具行      47.0px → 23.4px   （旧的 EP 32px 勾选框高度；现为页签行）
//   main 上边距      12px  → 8px
//   概览区          132.5px → 102.0px
//     标题行        22.5px → 18.0px
//     热力图格子块  100.0px → 79.0px （格子 12px → 9px，7 行每行省 3px）
//     单个瓦片      59.0px → 48.3px
import assert from 'node:assert/strict';
import test from 'node:test';
import { allRulesIncludingVue, effectiveDeclaration } from './lib/css-cascade.mjs';

const RULES = allRulesIncludingVue();

/** 层叠后的生效值（读不到时是 null——判据里要显式区分 null 与「值不对」）。 */
const eff = (tokens, prop) => effectiveDeclaration(tokens, RULES, prop);

/** 规则原文：给层叠工具读不准的那类（`:deep()`、祖先条件）用。 */
const ruleBySelector = (selector) => RULES.find((r) => r.selector === selector);

test('外部工具页签行保持紧凑，不再被 EP 的 32px 勾选框撑高', () => {
  // 勾选框已经删除；页签行自己给上下内边距，高度随内容，不会回到 47px。
  assert.equal(eff(['usage-source-tabs'], 'padding'), '2px', '页签行的分组内边距必须保持紧凑');
  assert.equal(
    eff(['usage-source-tabs'], 'margin-bottom'),
    '10px',
    '页签行与下方统计之间只留 10px'
  );
  assert.equal(
    eff(['usage-source-tab'], 'padding'),
    '5px 11px',
    // 选中态改用 1px 品牌色描边（基础态是 1px 透明边框防跳动），内外边距
    // 各减 1px 抵掉边框，页签外盒仍与旧的 6px 12px 一样高，不把这一行撑大。
    '页签自身内边距回到更大档，会把这一行撑高'
  );
  assert.equal(eff(['usage-source-tab'], 'line-height'), '1', '页签行高必须压到 1');
  // 旧的 `.usage-sources .el-checkbox` 覆盖必须删干净：页面里已经没有那一行，
  // 留着只会误伤别处的 el-checkbox。
  const dead = RULES.filter(
    (r) => r.selector.includes('usage-sources') && r.selector.includes('el-checkbox')
  );
  assert.equal(dead.length, 0, `旧的勾选框覆盖没删干净：${dead.map((r) => r.selector).join('、')}`);
});

test('概览两栏与瓦片的间距收紧，但列数与跨列不变', () => {
  assert.equal(eff(['usagewin-main'], 'padding'), '8px 14px 8px', 'main 的上内边距回到 12px，标注区就高 4px');
  assert.equal(eff(['usage-overview'], 'gap'), '24px', '概览 KPI 与热力图两栏间距按合同 §8.2 取 24px');
  assert.equal(eff(['usage-overview-stats'], 'gap'), '5px', '瓦片之间的间距回到 6px');
  assert.equal(eff(['usage-overview-heat'], 'padding-left'), '10px', '热力图左栏的留白回到 14px');
  // 列数与跨列**不许动**：1 行放不下「最常用模型」的名字（会被截断），而且概览的
  // 高度由热力图那一栏支配，改成 1 行并不省高度。
  assert.equal(
    eff(['usage-overview-stats'], 'grid-template-columns'),
    'repeat(3, minmax(0, 1fr))',
    '瓦片必须仍是 3 列'
  );
  assert.equal(
    eff(['usage-summary-card', 'wide'], 'grid-column'),
    'span 2',
    '「最常用模型」那张必须仍跨 2 列'
  );
});

test('瓦片本身：内边距、圆角、标签行高、数值字号', () => {
  assert.equal(eff(['usage-summary-card'], 'padding'), '4px 9px', '瓦片内边距回到 6/10');
  assert.equal(eff(['usage-summary-card'], 'border-radius'), 'var(--radius-card)', '瓦片圆角应走 --radius-card');
  // 全局行高 1.5 让标签这行占 18px（实测），一行标签白占 3px。
  assert.equal(eff(['usage-summary-label'], 'line-height'), '1.35', '标签行高回到 1.5，白占 3px');
  assert.equal(eff(['usage-summary-value'], 'font-size'), 'var(--fs-8)', '数值字号回到 18px');
  assert.equal(eff(['usage-summary-value'], 'line-height'), '1.3', '数值的行高没压');
});

test('活跃热力图：格子缩到 9px，标题行只压这一栏', () => {
  // 热力图是 7 行 × 13 列，格子每边少 3px 就省下 21px 的整块高度（实测格子块
  // 100px → 79px）。图例里那几枚也用同一条规则，跟着一起变小。
  assert.equal(eff(['usage-heat-cell'], 'width'), '9px', '热力图格子回到 12px，整块就高 21px');
  assert.equal(eff(['usage-heat-cell'], 'height'), '9px', '热力图格子回到 12px');
  assert.equal(eff(['usage-heat-cell'], 'border-radius'), '2px', '格子的圆角回到 3px');
  // 标题行：这一栏的标题行从 22.5px 压到 18.0px。
  assert.equal(
    eff(['usage-section-head'], 'margin-bottom'),
    '5px',
    '热力图标题行的下外边距回到 10px'
  );
  // **字号不许压**：全仓块标题（h2/h3）的下限是 15px（designAlignment.test.js
  // 「全仓没有低于 15px 的块标题」）。那一条守的是屏幕层级，不是这一行的高度——
  // 压缩只能从行高和下外边距上来。
  assert.equal(
    eff(['usage-section-head', 'h3'], 'font-size'),
    'var(--fs-subtitle)',
    '热力图标题的字号不许压到 15px 以下——全仓块标题的下限是 15px'
  );
  assert.equal(eff(['usage-section-head', 'h3'], 'line-height'), '1.2', '热力图标题的行高没压');
  assert.equal(eff(['usage-source-chip'], 'font-size'), 'var(--fs-4)', '热力图那枚来源牌字号回到 11px');
  assert.equal(eff(['usage-source-chip'], 'line-height'), '14px', '热力图那枚来源牌行高回到 16px');
  assert.equal(eff(['usage-source-chip'], 'padding'), '0 6px', '热力图那枚来源牌内边距回到 0 7px');
  assert.equal(eff(['usage-legend'], 'font-size'), 'var(--fs-5)', '图例字号回到 12px');
});

test('压热力图不许压到另外两段的标题（读规则原文）', () => {
  // `.usage-section-head` 是「按天趋势」「模型用量」两段共用的：那两条的标题行
  // 尺寸不许跟着变小，所以**不能**改这条基线，只能在热力图那一栏上另开一条。
  // 层叠工具是祖先盲的（`.usage-overview-heat .usage-section-head` 的主语同样是
  // `.usage-section-head` 且特异度更高），所以这两条只能读规则原文。
  const base = ruleBySelector('.usage-section-head');
  assert.ok(base, '找不到 .usage-section-head 的基线规则');
  assert.match(base.body, /margin-bottom:\s*10px;/, '基线标题行的下外边距必须是 10px（另两段靠它）');
  assert.match(base.body, /gap:\s*10px;/, '基线标题行的间距必须是 10px');

  const baseH3 = ruleBySelector('.usage-section-head h3');
  assert.ok(baseH3, '找不到 .usage-section-head h3 的基线规则');
  assert.match(
    baseH3.body,
    /font-size:\s*var\(--fs-subtitle\)/,
    '基线标题字号必须仍是 var(--fs-subtitle)——压它会把「按天趋势」「模型用量」两段的标题一起变小'
  );
  assert.doesNotMatch(
    baseH3.body,
    /font-size:\\s*var\(--fs-5\)/,
    '基线标题字号不许直接写成 13px：那样两段标题跟着变小，压缩就溢出了热力图那一栏'
  );
});
