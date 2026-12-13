// 技能包管理的共享状态与动作：中央仓列表（一行一个包）、安装 / 更新 / 卸载。
// 安装与卸载对运行中的工作台即时生效，无需重启；长任务同样走 withProgress。
import { reactive } from 'vue';
import { toast } from '../shell/notify.js';
import { withProgress } from '../shell/progress.js';
import { createStatusSource, createUpdateChecker } from '../shell/async.js';
import { mcodeExperience } from '../kernel/experience.js';
import { refreshAll, store } from '../store.js';

export const skillStore = reactive({
  view: null,
  spec: '',
});

const SKILL_UPDATE_CHECK_TTL_MS = 15 * 60 * 1000;
/// 失败后的自动重试冷却（比成功 TTL 短）：手动点击不受它限制。
const SKILL_UPDATE_FAILURE_BACKOFF_MS = 5 * 60 * 1000;

// `originLabel` 已提到 `labels.js`（技能页与插件页共用），这里保留再导出，
// 避免既有调用点被迫同时改动。
export { originLabel } from '../shell/labels.js';

// 工作台是否在服务：决定动作提示是「即时生效」还是「下次启动可用」。
export function kernelRunningNow() {
  return !!(store.view && store.view.kernel && store.view.kernel.running);
}

// 体验开关开着才按「有 MiniMax」处理：技能库两个工作台共用，这一层不跟着
// 当前选中的内核变（内核维度已从页面级降到控件级）。非组件模块读 computed 的
// value；技能页模板用的是同一个 mcodeExperience。
function mcodeExperimental() {
  return mcodeExperience.value;
}

export function effectSuffix() {
  if (mcodeExperimental()) {
    return kernelRunningNow() ? '，DeepSeek 即时生效（MiniMax 下次启动时同步）' : '，下次启动工作台后生效';
  }
  return kernelRunningNow() ? '，对运行中的工作台即时生效' : '，下次启动工作台后可见';
}

export function installSkill() {
  const raw = skillStore.spec.trim();
  if (!raw) {
    toast('请先填写 git 仓库地址，例如 https://github.com/owner/repo.git', 4000, 'warning');
    return Promise.resolve(false);
  }
  skillStore.spec = '';
  return withProgress(
    {
      cmd: 'skill_install',
      start: '正在安装技能包 ' + raw + ' …',
      done: '技能包 ' + raw + ' 已安装' + effectSuffix() + (mcodeExperimental() ? '。' : '；新开一个工作台会话即可调用。'),
      fail: '安装失败：' + raw,
    },
    (channel) => ({ spec: raw, onEvent: channel })
  );
}

export function updateSkill(id) {
  return withProgress(
    { cmd: 'skill_update', start: '正在更新技能包 …', done: '技能包已更新' + effectSuffix() },
    (channel) => ({ id, onEvent: channel })
  );
}

export function uninstallSkill(id) {
  return withProgress(
    { cmd: 'skill_uninstall', start: '正在卸载技能包 …', done: '技能包已卸载', fail: '卸载失败' },
    (channel) => ({ id, onEvent: channel })
  );
}

/// 启用/停用某个包里的单个技能（后端在活动根里 link/unlink，内核 watcher 即时生效）。
///
/// 这条命令此前只有后端实现与文档描述，面板从未调用过——「停用」是比整包卸载更轻的
/// 收手方式（保留在中央库、随时可恢复），却只能在面板外直接调命令。
export function setSkillEnabled(id, name, enabled) {
  const verb = enabled ? '启用' : '停用';
  return withProgress(
    {
      cmd: 'skill_set_enabled',
      start: `正在${verb}技能 ${name} …`,
      done: `技能 ${name} 已${verb}` + effectSuffix(),
      fail: `${verb}失败：${name}`,
    },
    (channel) => ({ id, name, enabled, onEvent: channel })
  );
}

/// 包级总开关：一次启用/停用整包全部技能（当前只有 pstack 镜像包这样呈现）。
///
/// 用户看到的是一行开关而不是 61 条逐项开关；后端保证「全开」是原子的
/// （中途遇到同名冲突会整批回滚，不会留半包）。
export function setPackageSkillEnabled(id, name, count, enabled) {
  const verb = enabled ? '启用' : '停用';
  return withProgress(
    {
      cmd: 'skill_set_package_enabled',
      start: `正在${verb} ${name} 全部 ${count} 项技能 …`,
      done: `${name} 全部 ${count} 项技能已${verb}` + effectSuffix(),
      fail: `${verb}失败：${name}`,
    },
    (channel) => ({ id, enabled, onEvent: channel })
  );
}

/// 包级 MiniMax 总开关：整包统一接入/不接入，不碰活动视图、不影响 DSH。
export function setPackageSkillMcodeEnabled(id, name, count, enabled) {
  const verb = enabled ? '启用' : '停用';
  return withProgress(
    {
      cmd: 'skill_set_package_mcode_enabled',
      start: `正在${verb} ${name} 全部 ${count} 项技能的 MiniMax 接入 …`,
      done: `已在 MiniMax ${verb} ${name} 全部 ${count} 项技能，下次启动生效`,
      fail: `${verb}失败：${name}`,
    },
    () => ({ id, enabled })
  );
}

/// 技能接入 MiniMax 的开关。安装与中央库是全局的，这里只改目标标记：
/// 不动物化、不影响 DSH；下次启动 MiniMax 工作台时同步。
export function setSkillMcodeEnabled(id, name, enabled) {
  const verb = enabled ? '启用' : '停用';
  return withProgress(
    {
      cmd: 'skill_set_mcode_enabled',
      start: `正在${verb}技能 ${name} …`,
      done: `已在 MiniMax ${verb}技能 ${name}，下次启动生效`,
      fail: `${verb}失败：${name}`,
    },
    () => ({ id, name, enabled })
  );
}

/// 把盖住活动视图的同名条目改名让路（只改名，不删除；回退 = 改回原名）。
///
/// 判据在后端（`~/.git` 存在且 `~/.dsh/skills`、`~/.agents/skills` 里有同名
/// 条目），这里只发命令：列表与落点由后端给，前端不拼路径。
export function moveAsideShadowedSkills() {
  return withProgress(
    {
      cmd: 'skill_move_aside_shadowed',
      start: '正在移走同名旧文件 …',
      done: '同名旧文件已改名备份' + effectSuffix(),
      fail: '移走失败',
    },
    (channel) => ({ onEvent: channel })
  );
}

/// 把占住活动视图位置、且不归技能库所有的那几份同名条目改名让路
/// （只改名，不删除；回退 = 改回原名）。
///
/// 判据在后端（`skill_conflict`），这里只发命令：列表、落点与「是哪两个版本」
/// 都由后端给，前端不拼路径、不解析告警文案。
export function moveAsideConflictingSkills() {
  return withProgress(
    {
      cmd: 'skill_move_aside_conflicts',
      start: '正在移走冲突的同名文件 …',
      done: '冲突文件已改名备份，现在可以点击启用了' + effectSuffix(),
      fail: '移走失败',
    },
    (channel) => ({ onEvent: channel })
  );
}

// 手动检查挂按钮 loading；面板进入时低频自检，启动期间失败静默。
// 策略（TTL / 逐包失败退避 / 互斥 / 去重 / 提示）见 async.js 的 createUpdateChecker。
export const checkSkillUpdates = createUpdateChecker({
  cmd: 'skill_check_updates',
  loadingKey: 'checkSkillUpdates',
  noun: '技能包',
  ttlMs: SKILL_UPDATE_CHECK_TTL_MS,
  failureBackoffMs: SKILL_UPDATE_FAILURE_BACKOFF_MS,
  itemFailureHint: '请检查网络或代理后重试；已安装技能不受影响',
  after: async (infos) => {
    await refreshAll();
    return infos;
  },
});

// refreshAll 的技能侧钩子。
export const refreshSkills = createStatusSource('skill_status', (view) => {
  skillStore.view = view;
});
