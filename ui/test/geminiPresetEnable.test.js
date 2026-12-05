// Gemini · Antigravity 的壳设置只保留启用开关、环境摘要与 CLI 管理；
// 角色跟随 DSH 当前预设，跟随状态、记忆 / 工具迁到工作台插件自带的
// 「设置 → 模型」卡片。
//
// 判据按模板 AST 写：只看字符串会漏掉「配置表单又被搬回模板」，
// 只跑逻辑又验不到关闭态没有第二份控件。
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const { parse } = require(require.resolve('@vue/compiler-sfc', { paths: [require.resolve('vue')] }));

const source = readFileSync(new URL('../src/acp/GeminiPresetSettings.vue', import.meta.url), 'utf8');
const panel = readFileSync(new URL('../src/shell/SettingsPanel.vue', import.meta.url), 'utf8');
const acp = readFileSync(new URL('../src/acp/acp.js', import.meta.url), 'utf8');
const { descriptor } = parse(source);
const script = descriptor.scriptSetup.content;
const ast = descriptor.template.ast;

const directive = (node, name) => (node.props || []).find((prop) => prop.type === 7 && prop.name === name);
const expOf = (node, name) => directive(node, name)?.exp?.content;

function walk(node, visit, ancestors = []) {
  for (const child of node.children || []) {
    visit(child, ancestors);
    walk(child, visit, ancestors.concat(child));
  }
}
function findAll(node, predicate) {
  const out = [];
  walk(node, (child, ancestors) => { if (predicate(child, ancestors)) out.push({ node: child, ancestors }); });
  return out;
}
function textOf(node) {
  return (node.children || []).map((child) => child.content ?? '').join('');
}
function functionBody(name) {
  const at = script.search(new RegExp('(?:async\\s+)?function\\s+' + name + '\\s*\\('));
  assert.ok(at >= 0, '找不到 ' + name);
  const open = script.indexOf('{', at);
  let depth = 0;
  for (let index = open; index < script.length; index += 1) {
    if (script[index] === '{') depth += 1;
    else if (script[index] === '}') {
      depth -= 1;
      if (depth === 0) return script.slice(open + 1, index);
    }
  }
  throw new Error(name + ' 的函数体没有闭合');
}

const enabledBranch = findAll(ast, (node) => node.tag === 'template' && expOf(node, 'if') === 'enabled')
  .map(({ node }) => node)[0];
assert.ok(enabledBranch, '开启态内容必须包在 v-if="enabled" 里');

test('壳设置不再渲染角色 / 工具配置组，但保留损坏预设的恢复入口', () => {
  for (const tag of ['el-input', 'el-collapse', 'el-collapse-item', 'textarea']) {
    assert.equal(findAll(ast, (node) => node.tag === tag).length, 0, `壳设置不应再渲染 ${tag}`);
  }
  assert.doesNotMatch(source, /保存预设/);
  assert.doesNotMatch(script, /savePreset|const dirty/);
  assert.doesNotMatch(source, /acp_save_preset/);
  assert.match(script, /recoverPreset/);
  const lead = findAll(ast, (node) => node.tag === 'p'
    && (node.props || []).some((prop) => prop.name === 'class' && prop.value?.content === 'gemini-preset__lead'));
  assert.equal(lead.length, 1, '关闭态要有一行说明');
  assert.match(script, /const DISABLED_NOTE = '开启后，Gemini 才会出现在工作台模型菜单/);
});

test('开关始终可见，warning 与 recoverable 恢复入口在开启态之外也能看到，并指向工作台卡片', () => {
  const enabledSwitch = findAll(ast, (node) => node.tag === 'el-switch'
    && (node.props || []).some((prop) => prop.name === 'aria-label' && prop.value?.content === '启用 Gemini · Antigravity 预设'));
  assert.equal(enabledSwitch.length, 1, '启用开关只有一枚');
  assert.ok(!enabledSwitch[0].ancestors.includes(enabledBranch), '启用开关在关闭态也要可见');
  const warnings = findAll(ast, (node) => node.tag === 'p' && expOf(node, 'if') === 'acpStore.preset.warning');
  assert.equal(warnings.length, 1, '通用 warning 只有一处');
  assert.ok(!warnings[0].ancestors.includes(enabledBranch), '通用 warning 必须在 enabled 之外，关闭态也能看到');
  const recover = findAll(ast, (node) => node.tag === 'el-button' && textOf(node).includes('保留损坏原件并保存'));
  assert.equal(recover.length, 1, 'recoverable 时必须有保留损坏原件的入口');
  assert.ok(!recover[0].ancestors.includes(enabledBranch), '禁用态没有工作台卡片时仍要能恢复');
  assert.match(script, /角色跟随 DSH 当前预设；跟随状态与工具在工作台「设置 → 模型」里查看/);
  const hints = findAll(ast, (node) => (node.props || []).some((prop) => prop.name === 'class'
    && prop.value?.content === 'gemini-preset__hint'));
  assert.equal(hints.length, 1, '工作台入口提示只有一句');
});

test('开启态保留 CLI / 内核 / 登录 / 授权摘要与刷新、选择 CLI 动作', () => {
  const summary = findAll(enabledBranch, (node) => (node.props || []).some((prop) => prop.name === 'class'
    && prop.value?.content === 'gemini-preset__summary'));
  assert.equal(summary.length, 1, '状态摘要只有一处');
  for (const label of ['CLI', '内核', '登录', '授权项目']) {
    assert.ok(summary[0].node.loc.source.includes(label), `状态摘要缺少「${label}」`);
  }
  const kernelReason = findAll(enabledBranch, (node) => node.tag === 'p'
    && (node.props || []).some((prop) => prop.name === 'class'
      && String(prop.value?.content ?? '').includes('gemini-preset__kernel-reason')));
  assert.equal(kernelReason.length, 1, '内核能力缺失的具体原因必须回到状态摘要');
  assert.match(kernelReason[0].node.loc.source, /kernelCompatibilityReason/);
  const actions = findAll(ast, (node) => (node.props || []).some((prop) => prop.name === 'class'
    && prop.value?.content === 'gemini-preset__actions'));
  const actionText = actions.map(({ node }) => node.loc.source).join('\n');
  assert.match(actionText, /重试/);
  assert.match(actionText, /选择 CLI/);
  assert.match(script, /refreshAcpSettings/, '状态读取失败时仍可重试');
  assert.match(script, /checkAcp/, '重新检测 / 确认路径仍然可用');
  assert.match(script, /chooseCliPath/, '选择 CLI 仍然可用');
  assert.match(script, /onMounted\(loadPreset\)/, '进入设置页仍要读取预设启用位与 warning');
});

test('关闭先确认，正文包含四条后果；取消不调用保存命令', () => {
  for (const consequence of [
    '模型菜单里的 Gemini 项会消失。',
    '正在使用 Gemini 的工作台窗口需要重启工作台后才回到默认模型。',
    '已保存的工具配置会保留，重新开启即恢复；角色继续跟随 DSH 当前预设。',
    '未保存的改动会丢弃。',
  ]) {
    assert.ok(script.includes(consequence), `关闭确认缺少后果：${consequence}`);
  }
  const toggle = functionBody('onToggleEnabled');
  assert.match(toggle, /if \(!next\) \{[\s\S]*?await confirmDialog\(DISABLE_TITLE, DISABLE_DETAIL, '关闭 Gemini'\)/);
  assert.match(toggle, /if \(!confirmed\) return;/, '取消必须直接返回，开关保持开启');
  const confirmAt = toggle.indexOf('confirmDialog');
  const recoverAt = toggle.indexOf('recoverPreset');
  const saveAt = toggle.indexOf('setPresetEnabled');
  assert.ok(confirmAt > -1 && saveAt > confirmAt, '确认在写盘之前');
  assert.ok(recoverAt > -1 && recoverAt < saveAt, '损坏预设先恢复成可读文件，再拨启用位');
  assert.match(toggle, /if \(!recovered\) return;/, '恢复失败必须中止启用，不能假装开关已变');
  assert.match(toggle, /if \(next\) await refreshAcpSettings\(\)/, '开启成功后刷新一次环境状态');

  const noCancel = toggle.replace('if (!confirmed) return;', '');
  assert.notEqual(noCancel, toggle);
  assert.throws(() => {
    assert.match(noCancel, /if \(!confirmed\) return;/);
  }, '反向验证必须命中取消分支');
});

test('启用位仍走独立命令，壳组件不提交角色 / 工具草稿', () => {
  assert.match(acp, /invoke\('acp_set_preset_enabled', \{ enabled \}\)/);
  const toggle = functionBody('onToggleEnabled');
  assert.doesNotMatch(toggle, /role|recallMemory|workspaceRead|workspaceSearch|goalTool|savePreset/);
  assert.doesNotMatch(script, /savePreset/);
});

test('设置页 ACP 卡片保留入口与说明，状态只由组件渲染一份', () => {
  assert.match(panel, /const ACP_NOTE = '调用你本机已安装的官方 Antigravity CLI，不读取或保存账号凭据。开启后 Gemini 才会出现在工作台模型菜单/);
  assert.match(panel, /角色跟随 DSH 当前预设，记忆与固定工具在工作台的「设置 → 模型」页尾查看/);
  assert.doesNotMatch(panel, /无需在此启用/);
  assert.match(panel, /<fieldset class="settings-port-group settings-acp-group">[\s\S]*?<GeminiPresetSettings \/>/);
  assert.doesNotMatch(panel, /acpStore\.status/, 'CLI / 登录 / 授权项目状态只能由预设卡片渲染，避免两套状态行');
});
