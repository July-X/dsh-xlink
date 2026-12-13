import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { readShellSource } from '../../scripts/lib/shell-source.mjs';

// pstack 的「启用范围」是**包级总开关**（2026-12-13 所有者要求）：开启即全包 61
// 项启用、关闭即全包禁用，不再枚举 61 行让用户逐个点。判据在后端
// `SkillRow.package_toggle`，只有镜像包为 true；其它社区包继续走逐技能分支。
//
// 这组用例钉住「面板分支 → 动作函数 → 命令 → Rust 签名与注册」整条链，以及
// 「主动关闭先确认、开启直接执行」「整包启用原子回滚」这两条行为合同。
const read = (path) => readFileSync(path, 'utf8');
const panel = read('ui/src/skills/SkillsPanel.vue');

function packageBranch() {
  const start = panel.indexOf('v-if="row.package_toggle"');
  assert.ok(start >= 0, '面板必须有 row.package_toggle 分支');
  const end = panel.indexOf('v-else', start);
  assert.ok(end > start, '包级分支后面必须有逐技能分支');
  return panel.slice(start, end);
}

test('包级分支只渲染一行总开关，不枚举子技能', () => {
  const branch = packageBranch();
  assert.match(branch, /全部 \{\{ row\.skills\.length \}\} 项技能/);
  // 一行 = 只出现一个 DeepSeek 标签与一个 MiniMax 标签。
  assert.equal((branch.match(/deepseek-wordmark/g) || []).length, 1);
  assert.equal((branch.match(/minimax-wordmark/g) || []).length, 1);
  // 绝不枚举：分支里不能出现按技能循环的 v-for。
  assert.doesNotMatch(branch, /v-for="skill in row\.skills"/);
  // 混合态与文件缺失用汇总标签呈现，而不是逐条铺开。
  assert.match(branch, /部分启用（\{\{ packageEnabledCount\(row\) \}\}\/\{\{ row\.skills\.length \}\}）/);
  assert.match(branch, /文件缺失（\{\{ packageMissingCount\(row\) \}\}）/);
});

test('非 pstack 包完全保持逐技能渲染', () => {
  const perSkill = panel.slice(panel.indexOf('v-else'));
  assert.match(perSkill, /v-for="skill in row\.skills"/);
  assert.match(perSkill, /toggleSkill\(row, skill, value\)/);
  assert.match(perSkill, /toggleSkillMcode\(row, skill, value\)/);
  assert.match(perSkill, /:loading="isLoading\(skillEnabledKey\(row\.id, skill\.name\)\)"/);
});

test('总开关初始值来自「整包都启用」，不是单条技能', () => {
  assert.match(
    panel,
    /function packageAllEnabled\(row\) \{\s*return row\.skills\.length > 0 && row\.skills\.every\(\(skill\) => skill\.enabled\)/
  );
  assert.match(
    panel,
    /function packageMcodeAllEnabled\(row\) \{\s*return row\.skills\.length > 0 && row\.skills\.every\(\(skill\) => skill\.mcode_enabled\)/
  );
  const branch = packageBranch();
  assert.match(branch, /:model-value="packageAllEnabled\(row\)"/);
  assert.match(branch, /:model-value="packageMcodeAllEnabled\(row\)"/);
});

test('主动关闭先弹确认框；取消不调命令，开启直接执行', () => {
  // 关闭 DSH 总开关：确认文案说清「即时生效 + 文件仍在中央库」。
  assert.match(panel, /async function togglePackageSkills\(row, value\) \{\s*if \(value === false\) \{/);
  assert.match(panel, /停用后将从 DeepSeek 工作台移除 ' \+ row\.name \+ ' 全部 ' \+ row\.skills\.length/);
  assert.match(panel, /文件仍保留在中央技能库，随时可重新开启/);
  // 关闭 MiniMax 总开关：不影响 DeepSeek 侧。
  assert.match(panel, /async function togglePackageMcode\(row, value\) \{\s*if \(value === false\) \{/);
  assert.match(panel, /不再同步 .* row\.name .* 全部 ' \+\s*row\.skills\.length \+ ' 项技能，不影响 DeepSeek 侧/);
  // 两个函数都必须在确认被取消时提前返回（否则取消也发命令）。
  const gate = (name) => {
    const start = panel.indexOf(`async function ${name}`);
    assert.ok(start >= 0, `缺少 ${name}`);
    return panel.slice(start, start + 800);
  };
  for (const name of ['togglePackageSkills', 'togglePackageMcode']) {
    const body = gate(name);
    assert.match(body, /const ok = await confirmDialog\(/);
    assert.match(body, /if \(!ok\) return;/);
    assert.match(body, /await withLoading\(package/);
  }
  // 开启（value === true）不经过确认分支：确认只在 `value === false` 里。
  assert.doesNotMatch(gate('togglePackageSkills'), /value === true/);
  assert.doesNotMatch(gate('togglePackageMcode'), /value === true/);
});

test('两个总开关各挂独立 loading 与 disabled 判据', () => {
  const branch = packageBranch();
  assert.match(branch, /:loading="isLoading\(packageEnabledKey\(row\.id\)\)"/);
  assert.match(branch, /:loading="isLoading\(packageMcodeKey\(row\.id\)\)"/);
  assert.match(branch, /:disabled="globalBusy"/);
  assert.match(branch, /:disabled="globalBusy \|\| !mcodeTargetReady"/);
  assert.match(panel, /function packageEnabledKey\(id\) \{\s*return `pkgEnabled:\$\{id\}`/);
  assert.match(panel, /function packageMcodeKey\(id\) \{\s*return `pkgMcode:\$\{id\}`/);
});

test('动作层把整包开关接到两条专用命令', () => {
  const skills = read('ui/src/skills/skills.js');
  assert.match(skills, /export function setPackageSkillEnabled\(id, name, count, enabled\)/);
  assert.match(skills, /cmd: 'skill_set_package_enabled'/);
  assert.match(skills, /\(channel\) => \(\{ id, enabled, onEvent: channel \}\)/);
  assert.match(skills, /export function setPackageSkillMcodeEnabled\(id, name, count, enabled\)/);
  assert.match(skills, /cmd: 'skill_set_package_mcode_enabled'/);
  assert.match(skills, /\(\) => \(\{ id, enabled \}\)/);
});

test('Rust 命令签名、注册与权限清单三处齐全', () => {
  const commands = readShellSource('commands.rs');
  const toggle = commands.match(/pub async fn skill_set_package_enabled\(([\s\S]*?)\)\s*->/);
  assert.ok(toggle, 'commands.rs 必须有 skill_set_package_enabled');
  for (const param of ['id: String', 'enabled: bool', 'on_event: Channel<String>']) {
    assert.ok(toggle[1].includes(param), '命令参数缺少 ' + param);
  }
  const mcode = commands.match(/pub async fn skill_set_package_mcode_enabled\(([\s\S]*?)\)\s*->/);
  assert.ok(mcode, 'commands.rs 必须有 skill_set_package_mcode_enabled');
  for (const param of ['id: String', 'enabled: bool']) {
    assert.ok(mcode[1].includes(param), '命令参数缺少 ' + param);
  }
  assert.match(readShellSource('lib.rs'), /commands::skill_set_package_enabled/);
  assert.match(readShellSource('lib.rs'), /commands::skill_set_package_mcode_enabled/);
  const acl = read('src-tauri/permissions/app-commands.json');
  assert.match(acl, /"skill_set_package_enabled"/);
  assert.match(acl, /"skill_set_package_mcode_enabled"/);
});

test('pstack 行的提示写清与上游差别和两条斜杠命令', () => {
  const branch = packageBranch();
  assert.match(branch, /pstack-dsh/, '提示要写清多出的适配技能');
  assert.match(branch, /\/pstack-dsh/);
  assert.match(branch, /\/poteto-mode/);
  assert.match(branch, /整包总开关/);
  // 提示只挂在包级分支；逐技能分支不该出现这份说明。
  const perSkill = panel.slice(panel.indexOf('<template v-else>'));
  assert.doesNotMatch(perSkill, /\/poteto-mode/);
});

test('后端整包切换是原子的：冲突时回滚新物化且不写清单', () => {
  const manage = readShellSource('manage.rs');
  assert.match(manage, /pub\(crate\) fn set_package_enabled_into\(/);
  // 中途失败：逆序撤回本次新物化的条目，然后直接返回错误（不 upsert）。
  assert.match(manage, /for done in newly_materialized\.iter\(\)\.rev\(\)/);
  assert.match(manage, /unmaterialize_entry\(home, &pkg_dir, &entry\);\s*\}\s*return Err\(error\);/);
  // 成功路径只写一次盘。
  assert.match(manage, /upsert_item_unlocked\(home, item\.clone\(\)\)\?;/);
  // MiniMax 整包开关一个锁、一次写盘，不碰活动视图。
  assert.match(manage, /pub\(crate\) fn set_package_mcode_enabled_into\(/);
  assert.match(manage, /\.all\(\|entry\| entry\.mcode_enabled == Some\(enabled\)\)/);
  // 包级总开关的判据只认镜像包 id，且由后端解析（前端不硬编码）。
  assert.match(readShellSource('builtin.rs'), /pub\(crate\) fn is_package_toggle_id\(id: &str\) -> bool/);
  assert.match(manage, /package_toggle: crate::skills::builtin::is_package_toggle_id\(&item\.id\)/);
  // 升级/重种时新增技能继承整包态（全关 → 新增也关；MiniMax 统一值同样继承）。
  assert.match(manage, /enabled: old\.map\(\|e\| e\.enabled\)\.unwrap_or\(!all_disabled\)/);
  assert.match(manage, /None => unified_mcode\.or\(opts\.new_mcode_enabled\)/);
});
