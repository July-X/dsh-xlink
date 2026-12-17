import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';

const panel = readFileSync('ui/src/plugins/PluginsPanel.vue', 'utf8');
const actions = readFileSync('ui/src/plugins/plugins.js', 'utf8');

test('插件安装提示只展示 npm 包名，不暗示可以从 Git 仓库自动安装', () => {
  const installTip = /const installPanelTip =([\s\S]*?);\n/.exec(panel)?.[1] ?? '';
  const precheckTip = /const precheckTip =([\s\S]*?);\n/.exec(panel)?.[1] ?? '';
  const placeholder = /placeholder="([^"]*npm[^"]*)"/.exec(panel)?.[1] ?? '';
  for (const [label, text] of Object.entries({ installTip, precheckTip, placeholder })) {
    assert.ok(text, `${label} 应存在`);
    assert.doesNotMatch(text, /GitHub|Git 来源|owner\/repo|仓库地址/i, `${label} 不得暗示 Git 安装`);
  }
  assert.match(placeholder, /npm 包名/);
  assert.match(installTip, /npm 包名/);
  assert.match(precheckTip, /插件自身的安装或构建脚本/);
  assert.equal(actions.match(/请先填写 npm 包名/g)?.length, 2);
  assert.doesNotMatch(actions, /请先填写仓库地址/);
});
