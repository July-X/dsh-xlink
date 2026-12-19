// 内置推荐插件：清单固定两个 npm 包、不钉版本（安装即取最新版）；未安装时才画
// 推荐行，装好后同一条中央库行把来源火漆印挂成「推荐」。
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { RECOMMENDED_PLUGINS, pendingRecommended, isRecommended } from '../src/plugins/recommended.js';

const read = (path) => readFileSync(path, 'utf8');

test('推荐清单只含这两个包，且不带版本号 / 标签（安装时由 npm 解析 latest）', () => {
  assert.deepEqual(
    RECOMMENDED_PLUGINS.map((plugin) => plugin.name),
    ['@xbzbing/dsh-git-panel', 'dsh-synapse'],
  );
  for (const plugin of RECOMMENDED_PLUGINS) {
    assert.match(
      plugin.name,
      /^(?:@[a-z0-9][\w.-]*\/)?[a-z0-9][\w.-]*$/,
      'spec 必须是不带版本 / 标签的裸包名，否则装到的不是此刻的最新版',
    );
    assert.ok(plugin.summary.length > 0, '名称及用途列需要一句说明');
  }
  assert.equal(new Set(RECOMMENDED_PLUGINS.map((plugin) => plugin.name)).size, RECOMMENDED_PLUGINS.length);
});

test('已安装的推荐插件不再画推荐行；状态未取回时也不先闪出来', () => {
  const names = RECOMMENDED_PLUGINS.map((plugin) => plugin.name);
  assert.deepEqual(pendingRecommended([]).map((plugin) => plugin.name), names);
  assert.deepEqual(
    pendingRecommended([{ name: names[0], origin: 'npm', installed_version: '1.0.0' }]).map((plugin) => plugin.name),
    [names[1]],
  );
  assert.deepEqual(pendingRecommended([{ name: names[0], origin: 'npm' }, { name: names[1], origin: 'npm' }]), []);
  assert.deepEqual(pendingRecommended(null).map((plugin) => plugin.name), names);
  // 同名 git fork 不算内置推荐：既不能顶掉 npm 推荐行，也不挂蓝色推荐印。
  assert.deepEqual(
    pendingRecommended([{ name: names[0], origin: 'git' }]).map((plugin) => plugin.name),
    names,
  );
  assert.equal(isRecommended(names[0], 'npm'), true);
  assert.equal(isRecommended(names[1], 'npm'), true);
  assert.equal(isRecommended(names[0], 'git'), false);
  assert.equal(isRecommended(names[0]), false);
  assert.equal(isRecommended('some-other-plugin', 'npm'), false);
  assert.equal(isRecommended(undefined), false);
});

test('推荐行的安装按钮复用现有预检 / 安装流程，且不清空输入框', () => {
  const panel = read('ui/src/plugins/PluginsPanel.vue');
  assert.match(panel, /import \{ pendingRecommended, isRecommended \} from '\.\/recommended\.js'/);
  assert.match(panel, /v-for="plugin in recommendedRows"/);
  assert.match(
    panel,
    /function installRecommended\(plugin\) \{\s*return precheckOn\.value \? precheckPlugin\(plugin\.name\) : installPlugin\(plugin\.name\);\s*\}/,
    '推荐行必须跟随预检开关选择预检或直装，并传裸包名',
  );
  assert.match(panel, /@click="installRecommended\(plugin\)"/);
  assert.match(panel, /pendingRecommended\(view\.value\.rows\)/, '推荐行必须剔除已安装的插件');
  assert.match(panel, /isRecommended\(row\.name, row\.origin\) \? 'plugin-seal--recommended' : 'plugin-seal--third'/);

  const actions = read('ui/src/plugins/plugins.js');
  assert.match(actions, /export function installPlugin\(specOverride\)/);
  assert.match(
    actions,
    /export function installPlugin\(specOverride\) \{[\s\S]*?const override = String\(specOverride \|\| ''\)\.trim\(\);\s*const raw = override \|\| pluginStore\.spec\.trim\(\);[\s\S]*?if \(!override\) \{\s*pluginStore\.spec = '';\s*\}/,
    '推荐行传入的 spec 不能把用户正在输入的内容清掉；空参数仍按输入框处理',
  );
});
