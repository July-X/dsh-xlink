// Gemini · Antigravity 预设的启用制（方案 A）：关闭时只留开关，开启后才显示
// 角色 / 工具 / 环境三组折叠；关闭必须确认四个后果，取消不能写盘。
//
// 判据按模板 AST 与可执行片段两条线写：只看字符串会漏掉「配置被搬到 v-if 外面」，
// 只执行逻辑又验不到默认态只有标题、说明与开关。
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { computed, ref } from 'vue';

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

test('关闭态只保留标题、一行说明与开关，配置控件全在 enabled 分支内', () => {
  const outside = findAll(ast, (node) => ['el-input', 'el-collapse', 'el-collapse-item'].includes(node.tag));
  for (const { ancestors } of outside) {
    assert.ok(ancestors.includes(enabledBranch), `${nodeTag(ancestors[ancestors.length - 1])} 不能出现在关闭态`);
  }
  const saveButtons = findAll(ast, (node) => node.tag === 'el-button' && textOf(node).includes('保存预设'));
  assert.equal(saveButtons.length, 1, '常规保存按钮只有一枚');
  assert.ok(saveButtons[0].ancestors.includes(enabledBranch), '保存按钮必须在 enabled 分支内');
  assert.match(source, /v-if="dirty && !acpStore\.preset\.recoverable"/, '保存按钮只在 dirty 时出现');
  const lead = findAll(ast, (node) => node.tag === 'p'
    && (node.props || []).some((prop) => prop.name === 'class' && prop.value?.content === 'gemini-preset__lead'));
  assert.equal(lead.length, 1, '关闭态要有一行说明');
  assert.match(script, /const DISABLED_NOTE = '开启后，Gemini 才会出现在工作台模型菜单/);
  assert.match(
    source,
    /<p v-if="acpStore\.preset\.warning"[\s\S]*?<\/p>\s*<template v-if="enabled">/,
    '通用 warning 必须在 enabled 之外，关闭态也能看到',
  );
  const enabledSwitch = findAll(ast, (node) => node.tag === 'el-switch'
    && (node.props || []).some((prop) => prop.name === 'aria-label' && prop.value?.content === '启用 Gemini · Antigravity 预设'));
  assert.equal(enabledSwitch.length, 1, '启用开关只有一枚');
  assert.ok(!enabledSwitch[0].ancestors.includes(enabledBranch), '启用开关在关闭态也要可见');
});

function nodeTag(node) {
  return node?.tag ?? '未知节点';
}

test('开启后三组折叠默认全部收起，标题右侧各有摘要', () => {
  assert.match(script, /const openGroups = ref\(\[\]\)/, '默认展开集合必须为空');
  const collapses = findAll(enabledBranch, (node) => node.tag === 'el-collapse');
  assert.equal(collapses.length, 1, '三组共用同一个折叠容器');
  const model = (collapses[0].node.props || []).find((prop) => prop.type === 7 && prop.name === 'model');
  assert.equal(model?.exp?.content, 'openGroups');
  const items = findAll(enabledBranch, (node) => node.tag === 'el-collapse-item').map(({ node }) => node);
  assert.deepEqual(items.map((node) => {
    const name = (node.props || []).find((prop) => prop.type === 6 && prop.name === 'name');
    return name?.value?.content;
  }), ['role', 'tools', 'environment']);
  const notes = findAll(enabledBranch, (node) => (node.props || []).some((prop) => prop.name === 'class'
    && prop.value?.content === 'gemini-preset__group-note'));
  assert.equal(notes.length, 3, '每组标题右侧都要有一行摘要');

  const expanded = script.replace('const openGroups = ref([])', "const openGroups = ref(['role'])");
  assert.notEqual(expanded, script);
  assert.doesNotMatch(expanded, /const openGroups = ref\(\[\]\)/);
});

test('关闭先确认，正文包含四条后果；取消不调用保存命令', () => {
  for (const consequence of [
    '模型菜单里的 Gemini 项会消失。',
    '正在使用 Gemini 的工作台窗口需要重启工作台后才回到默认模型。',
    '已保存的角色与工具配置会保留，重新开启即恢复。',
    '未保存的改动会丢弃。',
  ]) {
    assert.ok(script.includes(consequence), `关闭确认缺少后果：${consequence}`);
  }
  const toggle = functionBody('onToggleEnabled');
  assert.match(toggle, /if \(!next\) \{[\s\S]*?await confirmDialog\(DISABLE_TITLE, DISABLE_DETAIL, '关闭 Gemini'\)/);
  assert.match(toggle, /if \(!confirmed\) return;/, '取消必须直接返回，开关保持开启');
  const confirmAt = toggle.indexOf('confirmDialog');
  const saveAt = toggle.indexOf('setPresetEnabled');
  assert.ok(confirmAt > -1 && saveAt > confirmAt, '确认在写盘之前');
  assert.match(toggle, /if \(next\) await refreshAcpSettings\(\)/, '开启成功后刷新一次环境状态');

  const noCancel = toggle.replace('if (!confirmed) return;', '');
  assert.notEqual(noCancel, toggle);
  assert.throws(() => {
    assert.match(noCancel, /if \(!confirmed\) return;/);
  }, '反向验证必须命中取消分支');
});

test('启用位走独立命令，不携带面板草稿；dirty 保存仍提交全部五个字段', async () => {
  assert.match(acp, /invoke\('acp_set_preset_enabled', \{ enabled \}\)/);
  const toggle = functionBody('onToggleEnabled');
  assert.doesNotMatch(toggle, /role|recallMemory|workspaceRead|workspaceSearch|goalTool|savePreset/);

  const start = script.indexOf('const dirty = computed(() => ');
  assert.ok(start >= 0, '找不到 dirty 计算式');
  const exprStart = start + 'const dirty = computed(() => '.length;
  const exprEnd = script.indexOf(');', exprStart);
  const expr = script.slice(exprStart, exprEnd);
  const role = ref('');
  const recallMemory = ref(false);
  const goalTool = ref(false);
  const workspaceRead = ref(false);
  const workspaceSearch = ref(false);
  const acpStore = { preset: { role: '', recallMemory: false, goalTool: false, workspaceRead: false, workspaceSearch: false } };
  const dirty = new Function('computed', 'role', 'recallMemory', 'goalTool', 'workspaceRead', 'workspaceSearch', 'acpStore',
    `return computed(() => ${expr});`)(computed, role, recallMemory, goalTool, workspaceRead, workspaceSearch, acpStore);
  assert.equal(dirty.value, false);
  role.value = '新角色';
  assert.equal(dirty.value, true);
  role.value = '';
  goalTool.value = true;
  assert.equal(dirty.value, true);

  let payload = null;
  let recoverArg = null;
  const save = new Function('savePreset', 'role', 'recallMemory', 'goalTool', 'workspaceRead', 'workspaceSearch',
    `return function save(recover = false) {${functionBody('save')}}`)(
    (value, recover) => { payload = value; recoverArg = recover; return 'saved'; },
    role, recallMemory, goalTool, workspaceRead, workspaceSearch,
  );
  assert.equal(await save(true), 'saved');
  assert.deepEqual(payload, {
    role: '',
    recallMemory: false,
    goalTool: true,
    workspaceRead: false,
    workspaceSearch: false,
  });
  assert.equal(recoverArg, true);
});

test('设置页 ACP 卡片改成启用制说法，状态与环境详情只留一份', () => {
  assert.match(panel, /const ACP_NOTE = '调用你本机已安装的官方 Antigravity CLI，不读取或保存账号凭据。开启后 Gemini 才会出现在工作台模型菜单/);
  assert.doesNotMatch(panel, /无需在此启用/);
  assert.match(panel, /<fieldset class="settings-port-group settings-acp-group">[\s\S]*?<GeminiPresetSettings \/>/);
  assert.doesNotMatch(panel, /acpStore\.status/, 'CLI / 登录 / 授权项目状态只能由预设卡片渲染，避免两套状态行');
});
