import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

// 「字体显示优化（实验）」的副作用判据。真机像素证据见本轮 A/B 实拍报告：
// 12px 的侧栏分组标签（等宽字 + 中文回退）会退回灰度抗锯齿，版本脚注在
// 12px 时会被省略号截断。这里钉住最终采用的取舍，避免以后顺手把 12px 加回来。

const css = readFileSync('ui/src/shell/windows-text-rendering.css', 'utf8');
const mainJs = readFileSync('ui/src/main.js', 'utf8');

test('官网页签栏 chatstrip 不在字体实验范围内', () => {
  // chatstrip 是别人的页面 + 本地页签栏，字体实验的 --fs-* 覆盖不应落到它上面。
  // 这条与 windowsTextRendering.test.js 的入口判据同源，放在这里是为了让
  // 「A 实验作用范围」与字号取舍的判据在同一篇里看得到；布局本身没有变化来源。
  assert.match(
    mainJs,
    /if \(!isChatStrip\) initWindowsTextRendering\(isWindows, !isMainShell\)/,
    'chatstrip 必须在初始化入口被排除，否则 A 实验会改到官网页签栏'
  );
});

test('字体实验档：侧栏标签保留 11px 清晰度，版本脚注不被省略号截断', () => {
  const block = css.match(
    /html\[data-windows-text-rendering\] \.sidebar__section-label \{([^}]*)\}/
  );
  assert.ok(block, '缺少侧栏分组标签的实验覆盖');
  assert.match(
    block[1],
    /font-size:\s*11px/,
    '12px 的等宽中文标签在任何字距下都会退回灰度抗锯齿（实测 0/1/1.5/2px 全部一样），' +
      '按清晰度优先保留 11px'
  );
  assert.match(block[1], /letter-spacing:\s*0\.14em/, '保留原字距，避免视觉档位漂移');

  const version = css.match(
    /html\[data-windows-text-rendering\] \.sidebar__footer \.version-badge__text \{([^}]*)\}/
  );
  assert.ok(version, '缺少版本脚注的实验覆盖');
  assert.match(version[1], /white-space:\s*normal/, '版本脚注必须允许折行');
  assert.match(version[1], /text-overflow:\s*clip/, '版本脚注不许再用省略号');
  assert.match(version[1], /overflow-wrap:\s*anywhere/);
  const badge = css.match(
    /html\[data-windows-text-rendering\] \.sidebar__footer \.version-badge \{([^}]*)\}/
  );
  assert.ok(badge);
  assert.match(badge[1], /gap:\s*3px/, '收紧图标与文字的缝，给完整版本串留位置');
});
