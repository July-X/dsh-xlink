// 内置快照（pstack）在技能面板上的展示判据与回退动作。
//
// 判据只在后端：`SkillRow.builtin_version`（给人看的 `0.15.51 (6b545a7)`）与
// `SkillRow.builtin_commit`（镜像仓提交短 hash）由壳在状态快照里算好。前端
// **不得**从 `installed_version` 里反解版本、也不得硬编码镜像仓 URL/commit——
// 那样换个内置快照就得改前端，而漏改的表现是「回退按钮永久消失」。
import { withProgress } from '../shell/progress.js';

/// 版本格里的「内置 <版本>」文案；不是内置包时返回空串（模板据此不渲染 chip）。
export function builtinChipLabel(row) {
  if (!row || !row.builtin_version) return '';
  return '内置 ' + row.builtin_version;
}

/// 当前安装版本与内置快照的 commit 不一致时才给回退入口。
///
/// 相等说明用户手上就是内置那一版：回退没有意义，按钮不出现（也避免把
/// 「离线重装一遍」包装成一次操作）。两者都是后端给的字段，比较的是
/// commit 而不是给人看的版本串。
export function canRollbackBuiltin(row) {
  return !!(row && row.builtin_commit && row.installed_version !== row.builtin_commit);
}

/// 回退确认框的正文：说清三件事——会替换当前版本、开关保留、之后还能更新。
export function rollbackConfirmText(row) {
  const version = (row && row.builtin_version) || '内置快照';
  return (
    '将把 ' +
    ((row && row.name) || '该技能包') +
    ' 离线替换为应用内置版本 ' +
    version +
    '，保留每个技能的启用状态（含 MiniMax 开关）。\n\n' +
    '回退不联网；之后仍可在这一行点「更新」拉取镜像仓最新版。'
  );
}

/// 回退到应用内置版本。进度、成功与失败提示走统一的 withProgress，
/// 与更新/卸载共用 loading key 与错误呈现。
export function rollbackBuiltinSkill(id) {
  return withProgress(
    {
      cmd: 'skill_rollback_builtin',
      start: '正在用应用内置快照恢复技能包 …',
      done: '已回退到内置版本，逐技能启用状态保持不变；仍可点「更新」拉取最新版',
      fail: '回退到内置版本失败',
    },
    (channel) => ({ id, onEvent: channel })
  );
}
