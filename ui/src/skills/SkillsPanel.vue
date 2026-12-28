<script setup>
// 技能页：已安装技能包（来源 / 落地模式 / 版本 / 包内技能启停 + 更新 / 重新同步 /
// 仓库 / 卸载）+ 手动安装（git 来源，回车即装）。安装与卸载对运行中的工作台
// 即时生效。
//
// 排版目标：包信息与动作分区；版本 tag 与包名同行，包级说明收敛为单行并通过
// Tooltip 承载全文；逐技能开关放在包头，包体保持简洁。
import PageHeadIcon from '../shell/PageHeadIcon.vue';
import BuiltinVersionChip from './BuiltinVersionChip.vue';
import BuiltinRollbackAction from './BuiltinRollbackAction.vue';
import { mcodeExperience } from '../kernel/experience.js';
import { mcode, refreshMcodeStatus } from '../kernel/mcode.js';
import { computed, watch } from 'vue';
import { Refresh, InfoFilled, Download, TopRight, Delete, Link, DocumentCopy, Box } from '@element-plus/icons-vue';
import {
  skillStore,
  originLabel,
  installSkill,
  updateSkill,
  uninstallSkill,
  setSkillEnabled,
  setSkillMcodeEnabled,
  setPackageSkillEnabled,
  setPackageSkillMcodeEnabled,
  moveAsideShadowedSkills,
  moveAsideConflictingSkills,
  checkSkillUpdates,
} from './skills.js';
import { openExternalLink, confirmDialog } from '../shell/notify.js';
import { tildePath } from '../shell/labels.js';
import { globalBusy, isLoading, withLoading } from '../shell/loading.js';

const view = computed(() => skillStore.view);
// 技能库两个工作台共用：这一页不再按内核状态分叉。MiniMax 的同步结果只在
// 错误/失联时给提示，状态词统一在概览「系统健康 → 技能注册」里看。
// 体验偏好可能在首个 get_status 之后才到，一次性的 onMounted 会漏拉；跟偏好走。
watch(mcodeExperience, (enabled) => {
  if (enabled) refreshMcodeStatus();
}, { immediate: true });

// 被更高优先级的根盖住的活动条目。判据在后端，UI 只负责把它变成一个可点的
// 出路——告警文案是给人读的，不能让前端去解析那句话来决定显不显示按钮。
const shadowed = computed(() => (view.value && view.value.shadowed) || []);
const SHADOW_KEY = 'moveAsideShadowed';

// 确认框必须列出会被动到哪几条：这是一次改名（不是删除），但落点在壳平时
// 不写的地方，用户点确认之前有权先看见。
// 文案是纯文本——`confirmDialog` 没开 dangerouslyUseHTMLString，写 Markdown
// 星号会原样显示出来。
// 两个「改名让路」确认框共用的那句：改的是名不是内容。两个对话框只差
// 「为什么移」与「移走之后做什么」，那段共用的话不必各写一遍——上一次就是
// 因为各写一遍才出现逐字重复。
const RENAME_NOTICE = '下面这些文件会被改名备份（文件名加时间戳后缀），不会删除；改回原名即可恢复：';

async function moveAsideShadowed() {
  const lines = shadowed.value.map((e) => tildePath(e.path) + '（覆盖 ' + e.skill + '）');
  const ok = await confirmDialog(
    '移走同名旧文件？',
    RENAME_NOTICE + '\n' +
      lines.join('\n') +
      '\n\n移走后，在此处的启停和更新操作才会生效。',
    '改名备份'
  );
  if (!ok) return;
  await withLoading(SHADOW_KEY, moveAsideShadowedSkills);
}

// 活动视图里被同名条目占住、启用必然失败的条目。与 shadowed 同一条纪律：判据
// 在后端（view.conflicts），这里只把路径与来由摆到确认框里，不去解析告警文案。
// 这条曾是一个只有「关闭」的死胡同——判据已经精确到具体文件，按钮却不存在。
const conflicts = computed(() => (view.value && view.value.conflicts) || []);
const CONFLICT_KEY = 'moveAsideConflicts';

async function moveAsideConflicts() {
  const lines = conflicts.value.map(
    (e) => tildePath(e.path) + '（' + e.detail + '）'
  );
  const ok = await confirmDialog(
    '移走冲突的同名文件？',
    '技能生效目录中已有非本应用管理的同名文件，继续启用会冲突。\n' +
      RENAME_NOTICE + '\n' +
      lines.join('\n') +
      '\n\n移走后，回到上方开关点「启用」即可。',
    '改名备份'
  );
  if (!ok) return;
  await withLoading(CONFLICT_KEY, moveAsideConflictingSkills);
}

// 技能启停：面板此前只提供安装/卸载/更新/重新同步，启停虽然有完整的后端能力
// （skill_set_enabled + enabled:false 语义 + 启动对账），却只能在面板外直接调命令。
// 粒度是「包里的单个技能」——停用比整包卸载轻，条目留在中央库、随时可恢复。
function skillEnabledKey(id, name) {
  return `skillEnabled:${id}:${name}`;
}

function toggleSkill(row, skill, enabled) {
  return withLoading(skillEnabledKey(row.id, skill.name), () =>
    setSkillEnabled(row.id, skill.name, enabled)
  );
}

// MiniMax 那一侧的目标开关：改的是清单里的接入标记，不动物化、不影响 DSH。
// 与 DSH 开关同形，体验开启时出现；生效时机是下一次启动 MiniMax。
function skillMcodeKey(id, name) {
  return `skillMcode:${id}:${name}`;
}

function toggleSkillMcode(row, skill, enabled) {
  return withLoading(skillMcodeKey(row.id, skill.name), () =>
    setSkillMcodeEnabled(row.id, skill.name, enabled)
  );
}

// --- 包级总开关（只有 row.package_toggle 的包，例如 pstack） ------------------
//
// 所有者要求「启用范围」对 pstack 是一个总开关：开启 = 全包启用，关闭 = 全包
// 禁用，不在 61 条逐项开关里让用户选。判据在后端（`package_toggle`），UI 只按
// 它选择渲染方式；其它社区包仍走上面的逐技能分支，行为不变。
function packageEnabledKey(id) {
  return `pkgEnabled:${id}`;
}

function packageMcodeKey(id) {
  return `pkgMcode:${id}`;
}

function packageAllEnabled(row) {
  return row.skills.length > 0 && row.skills.every((skill) => skill.enabled);
}

function packageMcodeAllEnabled(row) {
  return row.skills.length > 0 && row.skills.every((skill) => skill.mcode_enabled);
}

function packageEnabledCount(row) {
  return row.skills.filter((skill) => skill.enabled).length;
}

// 历史数据里可能出现混合启用态（老版本逐项关过、或升级前的手工状态）：
// 总开关仍可用，但要如实标出「部分启用」，不能让用户以为整包全开。
function packagePartiallyEnabled(row) {
  const enabled = packageEnabledCount(row);
  return enabled > 0 && enabled < row.skills.length;
}

function packageMissingCount(row) {
  return row.skills.filter((skill) => skill.enabled && !skill.present).length;
}

// MiniMax 不可用的三种原因共用一份说明；单技能开关与包级总开关都从
// `mcodeStateNote` 取，别让一处改了、另一处还说「尚未安装」。
function mcodeStateNote() {
  if (!mcode.view?.instance_id) {
    return '尚未安装 MiniMax，安装后可在此控制是否启用。';
  }
  if (mcode.view.skills_state === 'legacy_unavailable') {
    return '当前为早期创建的实例，暂不支持自动同步技能。';
  }
  if (mcode.view.skills_state === 'platform_unavailable') {
    return '当前操作系统暂不支持 MiniMax 技能同步。';
  }
  return '';
}

function mcodeTip(state) {
  const note = mcodeStateNote();
  if (note) return 'MiniMax：' + state + '。' + note;
  return 'MiniMax：' + state + '，下次启动 MiniMax 工作台后生效，与 DeepSeek 互不影响。';
}

function packageMcodeTip(row) {
  return mcodeTip(packageMcodeAllEnabled(row) ? '整包已启用' : '整包未启用');
}

// 主动关闭要确认：一次开关会动 61 条技能，且对运行中的工作台即时生效。
// 开启不需要确认（加回来是用户的明确意图，且失败会整批回滚）。
async function togglePackageSkills(row, value) {
  if (value === false) {
    const ok = await confirmDialog(
      '停用 ' + row.name + ' 全部技能？',
      '停用后将从 DeepSeek 工作台移除 ' + row.name + ' 全部 ' + row.skills.length +
        ' 项技能并即时生效，文件仍保留在中央技能库，随时可重新开启。',
      '停用'
    );
    if (!ok) return;
  }
  await withLoading(packageEnabledKey(row.id), () =>
    setPackageSkillEnabled(row.id, row.name, row.skills.length, value)
  );
}

async function togglePackageMcode(row, value) {
  if (value === false) {
    const ok = await confirmDialog(
      '关闭 ' + row.name + ' 的 MiniMax 接入？',
      '关闭后下次启动 MiniMax 工作台将不再同步 ' + row.name + ' 全部 ' +
        row.skills.length + ' 项技能，不影响 DeepSeek 侧。',
      '关闭'
    );
    if (!ok) return;
  }
  await withLoading(packageMcodeKey(row.id), () =>
    setPackageSkillMcodeEnabled(row.id, row.name, row.skills.length, value)
  );
}

// 没建实例、或这个实例本来就不参与技能同步时，开关写进去也不会被同步——置灰并
// 说明缺的是哪一步，别让用户以为点了没反应。
const mcodeTargetReady = computed(() => {
  const state = mcode.view?.skills_state;
  return !!mcode.view?.instance_id
    && state !== 'legacy_unavailable'
    && state !== 'platform_unavailable';
});

function skillMcodeTip(skill) {
  return mcodeTip(skill.mcode_enabled ? '已启用' : '未启用');
}

// 存储位置与生效规则原本占整整一段正文（窄窗口下换行成两三行），收进标题旁的
// 信息气泡；两条路径都由后端返回（`store_root` 中央库 / `skills_root` 活动视图），
// 并按迁移面板的同一套规则把 home 折叠成 `~`。这里曾经把 `~/.dsh/skills-store/`
// 写死在前端，而 P5 之后中央库早已搬到 `skills/packages/`——后端搬了家、提示还
// 指着旧目录，正是「同一份路径在前端与 Rust 各写一遍」的必然结果。
const storeTip = computed(() => {
  const v = view.value || {};
  const store = tildePath(v.store_root) || '~/.dsh-xlink/skills/packages/';
  const active = tildePath(v.skills_root) || '~/.dsh-xlink/skills/active/';
  if (mcodeExperience.value) return '技能统一存放在 ' + store + '，安装后两个工作台均可按需启用：DeepSeek 即时生效，MiniMax 在下次启动时生效。';
  return (
    '技能统一存放在 ' + store +
    '，启用后自动映射到 ' + active +
    '。安装与卸载对运行中的工作台即时生效，无需重启。'
  );
});

// 模式（链接 / 复制）与来源（npm / git / local）都是只读状态，与名称同行展示；
// 动作区只保留真正可点的按钮，卸载与其它动作靠一条竖分隔线隔开。

// GitHub dsh-skill topic。提到常量是因为社区资源卡里有两处用到它（浏览按钮的
// 跳转目标、卡头 caption 之外的说明），原先分散写成字面量，改域名要改两处。
const SKILL_TOPIC_URL = 'https://github.com/topics/dsh-skill';

// 页头说明收进标题旁的 ⓘ（Kami 合同 §3.1）。
const PAGE_DESC = '管理已安装的技能包与包内技能，并从社区资源安装新的技能。';
</script>

<template>
  <section class="panel">
    <div class="page-head">
      <div class="page-head__text"><PageHeadIcon :page="'skills'" />
        <h1 class="page-title">技能</h1>
        <el-tooltip placement="bottom-start" effect="dark" :content="PAGE_DESC">
          <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="PAGE_DESC"><InfoFilled /></el-icon>
        </el-tooltip>
      </div>
    </div>
    <el-alert v-if="mcodeExperience && mcode.view?.skills_error" type="error" :closable="false" :title="mcode.view.skills_error" />
    <div class="card entity-card">
      <div class="card-head">
        <h2 class="card-head-with-tip">
          <span class="card-title-icon" aria-hidden="true"><el-icon><Box /></el-icon></span>
          <span>已安装</span>
          <el-tooltip placement="top" :show-after="80" effect="dark" :content="storeTip">
            <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="storeTip"><InfoFilled /></el-icon>
          </el-tooltip>
        </h2>
        <span class="head-meta">
          <span v-if="view && view.updates" class="muted">{{ view.updates }} 个可更新</span>
          <el-button
            text
            :icon="Refresh"
            :loading="isLoading('checkSkillUpdates')"
            :disabled="globalBusy"
            @click="checkSkillUpdates({ busy: true, toastOnUpdates: true })"
          >
            检查更新
          </el-button>
        </span>
      </div>
      <!-- 警告文案自带可执行的下一步（清单损坏、清单缺失、被同名条目盖住…），
           模板**不要**再统一追加「重启应用会自动修复」：那对「清单缺失」是假的
           （reconcile 不会凭空重建 store.json），对「被盖住」更是假的（重启什么
           都不会改变内核的 rank 次序）——一句对两条都不成立的建议，比没有更糟。 -->
      <el-alert
        v-if="view && view.warning"
        :title="mcodeExperience ? 'DeepSeek 技能：' + view.warning : view.warning"
        type="warning"
        :closable="false"
        show-icon
      />
      <!-- 告警的出路。按钮只在判据非空时出现（`view.shadowed` / `view.conflicts`），
           文案自带的「删掉上面列出的条目」是兜底——判据与路径都由后端给出。 -->
      <div v-if="shadowed.length" class="shadow-actions">
        <span class="muted">
          发现 {{ shadowed.length }} 个更高优先级的本地同名文件，会覆盖此处管理的技能；移走前请核对路径。
        </span>
        <el-button
          size="small"
          type="warning"
          plain
          :loading="isLoading(SHADOW_KEY)"
          :disabled="globalBusy"
          @click="moveAsideShadowed"
        >
          移走同名旧文件
        </el-button>
      </div>
      <div v-if="conflicts.length" class="shadow-actions">
        <span class="muted">
          发现 {{ conflicts.length }} 个同名文件冲突，继续启用会失败；移走前请核对路径。
        </span>
        <el-button
          size="small"
          type="warning"
          plain
          :loading="isLoading(CONFLICT_KEY)"
          :disabled="globalBusy"
          @click="moveAsideConflicts"
        >
          移走冲突文件
        </el-button>
      </div>

      <div class="skills-table" role="table" aria-label="已安装技能">
        <div class="skills-table__head" role="row">
          <span role="columnheader">技能 / 包名</span>
          <span role="columnheader">来源</span>
          <span role="columnheader">版本</span>
          <span role="columnheader">启用范围</span>
          <span role="columnheader">操作</span>
        </div>
        <el-empty v-if="view && (!view.rows || view.rows.length === 0)" description="尚未安装任何技能包。" :image-size="56" />
        <div v-for="row in view ? view.rows : []" :key="row.id" class="skills-row" role="row">
          <div class="skills-row__main" role="cell">
            <div class="entity-head">
              <span class="entity-name">{{ row.name }}</span>
              <span v-if="row.actual_mode === 'copy'" class="mode-chip">
                <el-icon class="mode-chip-icon"><DocumentCopy /></el-icon>复制
              </span>
              <span v-else-if="row.actual_mode === 'link'" class="mode-chip mode-chip-link">
                <el-icon class="mode-chip-icon"><Link /></el-icon>链接
              </span>
            </div>
            <el-tooltip v-if="row.description" placement="top" effect="dark" :content="row.description">
              <span class="entity-desc skill-package-description">{{ row.description }}</span>
            </el-tooltip>
          </div>
          <div class="skills-row__origin" role="cell">
            <span class="origin-chip" :class="'origin-chip-' + row.origin">{{ originLabel(row.origin) }}</span>
          </div>
          <div class="skills-row__version" role="cell">
            <!-- 竖排：上行是当前版本（及箭头 / 锁定），下行是内置快照 chip。
                 横排放不下 `0.15.51` + `内置 0.15.51 (6b545a7)`（约 260px），
                 窄一点的版本列会被 chip 撑破、压到「启用范围」列上。 -->
            <div class="skills-version-main">
              <span class="meta-version">{{ row.installed_version || '—' }}</span>
              <span v-if="row.latest_version" class="meta-upgrade">→ {{ row.latest_version }}</span>
              <span v-if="row.pinned && row.origin !== 'local'" class="meta-pinned">已锁定版本</span>
            </div>
            <!-- 内置快照版本 chip：只有壳给出 `builtin_version` 且包 id 匹配时
                 才有内容，判据在后端（见 skills/builtinSnapshot.js）。 -->
            <BuiltinVersionChip :row="row" />
          </div>
          <div class="skills-row__targets" role="cell">
            <!-- 包级总开关（pstack）：一行管全包，不枚举 61 条子技能。
                 判据在后端 `row.package_toggle`，其它社区包继续走下面的逐技能分支。 -->
            <div v-if="row.package_toggle" class="skill-package-toggle">
              <!-- 摘要与开关分行：混在一个 inline-flex 里时「全部 61 项技能 +
                   DeepSeek」占满首行，MiniMax 被挤到第二行孤零零挂着。 -->
              <div class="skill-package-summary">
                <span class="target-name">全部 {{ row.skills.length }} 项技能</span>
                <span v-if="packagePartiallyEnabled(row)" class="target-name">
                  部分启用（{{ packageEnabledCount(row) }}/{{ row.skills.length }}）
                </span>
                <el-tag v-if="packageMissingCount(row) > 0" size="small" type="warning" effect="plain">
                  文件缺失（{{ packageMissingCount(row) }}）
                </el-tag>
                <!-- 与上游 pstack 的差别和用法：只挂在包级行，不占常驻空间。
                     依据见设计稿 3、4.3、4.4、4.5；文案改动时同步
                     `ui/test/skillPackageToggle.test.js` 的断言。 -->
                <el-tooltip placement="top" effect="dark">
                  <template #content>
                    和上游 pstack 的差别<br />
                    · 多一个适配技能 pstack-dsh：映射 Cursor 的工具名和包内路径<br />
                    · 启用是整包总开关，不逐条开关<br />
                    · MiniMax 侧默认关，要用面板的 MiniMax 总开关整包打开<br />
                    · 包内 {{ row.skills.length }} 条技能不进模型目录，从 / 菜单手动打<br />
                    <br />
                    怎么用<br />
                    · 新会话先打 /pstack-dsh，再打 /poteto-mode<br />
                    · 更新点「检查更新」，更新过才会出现「回退到内置版本」
                  </template>
                  <el-icon
                    class="head-tip-icon"
                    tabindex="0"
                    role="note"
                    aria-label="pstack 集成与上游的差别和使用方法"
                  ><InfoFilled /></el-icon>
                </el-tooltip>
              </div>
              <div class="skill-targets">
                <!-- 主动关闭会一次摘掉整包技能，所以先弹确认框；开启直接执行
                     （后端保证全开是原子的，中途冲突整批回滚）。 -->
                <span class="target-control" tabindex="0" :aria-label="'DeepSeek：' + row.name">
                  <span class="target-label deepseek-wordmark">DeepSeek</span>
                  <el-switch
                    :model-value="packageAllEnabled(row)"
                    :loading="isLoading(packageEnabledKey(row.id))"
                    :disabled="globalBusy"
                    size="small"
                    :aria-label="(packageAllEnabled(row) ? '停用 ' : '启用 ') + row.name + ' 全部技能'"
                    @change="(value) => togglePackageSkills(row, value)"
                  />
                </span>
                <el-tooltip v-if="mcodeExperience" placement="top" :content="packageMcodeTip(row)">
                  <span class="target-control" tabindex="0" :aria-label="'MiniMax：' + packageMcodeTip(row)">
                    <span class="target-label minimax-wordmark">MiniMax</span>
                    <el-switch
                      :model-value="packageMcodeAllEnabled(row)"
                      :loading="isLoading(packageMcodeKey(row.id))"
                      :disabled="globalBusy || !mcodeTargetReady"
                      size="small"
                      :aria-label="'MiniMax 接入技能 ' + row.name + ' 全部技能'"
                      @change="(value) => togglePackageMcode(row, value)"
                    />
                    <span v-if="packageMcodeAllEnabled(row)" class="target-state">下次启动生效</span>
                  </span>
                </el-tooltip>
              </div>
            </div>
            <template v-else>
            <div v-for="skill in row.skills" :key="'skill-control-' + skill.name" class="skill-targets">
              <el-tag v-if="skill.enabled && !skill.present" size="small" type="warning" effect="plain">
                文件缺失
              </el-tag>
              <!-- 安装与中央库是全局的，开关只决定哪个内核读到这份技能：
                   DSH 对运行中的工作台即时生效，MiniMax 在下次启动时同步。
                   一个包里有多个技能时标出技能名，否则两枚开关分不清管哪一条。 -->
              <span v-if="row.skills.length > 1" class="target-name">{{ skill.name }}</span>
              <span class="target-control" tabindex="0" :aria-label="'DeepSeek：' + skill.name">
                <span class="target-label deepseek-wordmark">DeepSeek</span>
                <el-switch
                  :model-value="skill.enabled"
                  :loading="isLoading(skillEnabledKey(row.id, skill.name))" :disabled="globalBusy"
                  size="small" :aria-label="(skill.enabled ? '停用 ' : '启用 ') + skill.name"
                  @change="(value) => toggleSkill(row, skill, value)"
                />
              </span>
              <el-tooltip v-if="mcodeExperience" placement="top" :content="skillMcodeTip(skill)">
                <span class="target-control" tabindex="0" :aria-label="'MiniMax：' + skillMcodeTip(skill)">
                  <span class="target-label minimax-wordmark">MiniMax</span>
                  <el-switch
                    :model-value="skill.mcode_enabled"
                    :loading="isLoading(skillMcodeKey(row.id, skill.name))"
                    :disabled="globalBusy || !mcodeTargetReady"
                    size="small" :aria-label="'MiniMax 接入技能 ' + skill.name"
                    @change="(value) => toggleSkillMcode(row, skill, value)"
                  />
                  <span v-if="skill.mcode_enabled" class="target-state">下次启动生效</span>
                </span>
              </el-tooltip>
            </div>
            </template>
          </div>
          <div class="skills-row__actions entity-actions" role="cell">
            <!-- 回退到内置版本：当前安装版本与内置快照 commit 不一致时才出现。
                 判据与确认文案都在 skills/builtinSnapshot.js，前端不解析版本串。 -->
            <BuiltinRollbackAction :row="row" />
            <el-tooltip v-if="row.latest_version" :content="'更新到 ' + row.latest_version" placement="top" effect="dark">
              <el-button
                class="entity-action entity-action-update"
                size="small"
                type="primary"
                circle
                :icon="Download"
                :aria-label="'更新技能 ' + row.name + ' 到 ' + row.latest_version"
                :title="'更新技能 ' + row.name + ' 到 ' + row.latest_version"
                :disabled="globalBusy"
                @click="updateSkill(row.id)"
              />
            </el-tooltip>
            <el-tooltip v-else-if="row.origin === 'local'" content="重新同步本地目录" placement="top" effect="dark">
              <el-button
                class="entity-action"
                size="small"
                circle
                :icon="Refresh"
                :aria-label="'重新同步 ' + row.name"
                :title="'重新同步 ' + row.name"
                :disabled="globalBusy"
                @click="updateSkill(row.id)"
              />
            </el-tooltip>
            <el-tooltip v-if="row.repo_url" content="打开仓库" placement="top" effect="dark">
              <el-button
                class="entity-action"
                size="small"
                circle
                :icon="TopRight"
                :aria-label="'在浏览器打开 ' + row.name + ' 的仓库'"
                :title="'在浏览器打开 ' + row.name + ' 的仓库'"
                :disabled="globalBusy"
                @click="openExternalLink(row.repo_url, '仓库地址')"
              />
            </el-tooltip>
            <span class="entity-action-sep" aria-hidden="true"></span>
            <el-popconfirm
              :title="`确认卸载技能包「${row.name}」？`"
              confirm-button-text="卸载"
              cancel-button-text="取消"
              width="240"
              @confirm="uninstallSkill(row.id)"
            >
              <template #reference>
                <el-button
                  class="entity-action entity-action-danger"
                  size="small"
                  circle
                  :icon="Delete"
                  :aria-label="'卸载技能包 ' + row.name"
                  :title="'卸载技能包 ' + row.name"
                  :disabled="globalBusy"
                />
              </template>
            </el-popconfirm>
          </div>
        </div>
      </div>
    </div>

    <!-- 社区资源卡。2026-10-07 按设计稿从「已安装」卡里拆出来：原先手动安装是
         已安装卡底部的一条虚线分隔加输入框，读起来像「装完了顺手在这里补一个」，
         而它其实是另一件事——包的来源在社区，与本地已装状态无关。
         **不画「技能状态」卡**：设计稿那张写着「启用状态 4 / 4」「活动视图 已同步」，
         后者后端没有返回对应状态，硬写就是编数据（设计说明「不能从设计稿推断出的
         内容」）。 -->
    <div class="card community-card">
      <div class="card-head">
        <!-- 用 `<h2>` 而不是 `<span class="card-title">`：后者全仓没有对应规则，
             字号直接继承 body 的 14px，于是「社区资源」比同一张卡里的「技能社区」
             还小、比上面那张卡的标题小 3px——同一页里三档标题（2026-10-08 用户报
             「技能页没调整完」）。其余面板的卡头标题也都是 `<h2>`，这里跟着走，
             `.card h2` 那一份（17px / 700）自动生效。 -->
        <h2>
          <span class="card-title-icon" aria-hidden="true"><el-icon><Link /></el-icon></span>
          社区资源
        </h2>
        <span class="card-caption">GitHub 社区技能合集</span>
      </div>
      <!-- 一句「社区在哪、这里没有什么」+ 一个打开 topic 的按钮。面板里**没有**
           技能目录查询 / 筛选 / 排序列表——那是设计说明里的「候选计划」，把这条
           边界写在页面上，好过让用户以为搜索框失灵。 -->
      <div class="community-browse-row">
        <div class="community-resource-main">
          <div class="community-title">技能社区</div>
          <div class="community-meta community-resource-meta">
            可在 GitHub 社区浏览更多公开技能，复制仓库地址到下方即可安装。
          </div>
        </div>
        <el-button
          class="btn-action"
          size="small"
          :disabled="globalBusy"
          aria-label="打开 GitHub dsh-skill topic"
          @click="openExternalLink(SKILL_TOPIC_URL, '技能社区')"
        >
          前往 GitHub 浏览
        </el-button>
      </div>
      <div class="community-install">
        <div class="community-title">
          手动安装
          <el-tooltip placement="top" effect="dark">
            <template #content>
              支持以下 git 来源：<br />
              · 仓库地址：https://github.com/owner/repo.git<br />
              · GitHub 简写：owner/repo<br />
              · 追加 #tag 可锁定版本
            </template>
            <el-icon class="head-tip-icon"><InfoFilled /></el-icon>
          </el-tooltip>
        </div>
        <!-- 复用全局 `.install-row`（`display:flex; gap:8px`，`.el-input` 自动
             `flex:1`），不另写一份 grid：它就是「输入 + 按钮」两列，插件页的
             手动安装也在用同一条。 -->
        <div class="install-row">
          <el-input
            v-model="skillStore.spec"
            placeholder="https://github.com/owner/skill-repo"
            spellcheck="false"
            clearable
            @keyup.enter="installSkill"
          >
            <template #suffix>
              <span class="muted" title="按 Enter 开始安装">↵</span>
            </template>
          </el-input>
          <!-- 设计稿这一格是「输入 + 按钮」两列。原先只有输入框、靠回车提交，
               看着像搜索框而不是安装入口——动作藏在一次按键里，用户不容易
               知道「填完要按回车」。按钮与回车走同一个 installSkill。
               **不挂 `:loading`**：`installSkill` 走的是 `withProgress`（长任务），
               不经过 `withLoading`，`isLoading('…')` 对它永远是 false——挂上去
               就是一个永远不转的假 loading。在途状态由进度浮层负责表达。 -->
          <el-button
            class="btn-action"
            type="primary"
            :disabled="globalBusy || !skillStore.spec.trim()"
            @click="installSkill"
          >
            安装
          </el-button>
        </div>
        <p class="community-meta">
          支持 GitHub 地址或 owner/repo 简写，追加 #tag 可锁定版本；安装完成后在上方管理。
        </p>
      </div>
      <div class="skill-remediation-note">
        <span>异常时</span>
        <span>{{ mcodeExperience ? '遇到同名覆盖或文件冲突时，可将旧文件改名备份（自动加时间戳后缀），不会删除原文件；MiniMax 同步遇冲突时也会保留已有文件，按提示检查即可。' : '遇到同名覆盖或文件冲突时，可将旧文件改名备份（自动加时间戳后缀），不会删除原文件。' }}</span>
      </div>
    </div>
  </section>
</template>

<style scoped>
/* 告警与它的出路排成一行：告警条本身要占满宽度，按钮跟在下面一行右侧，
   不去挤 `el-alert` 的可点区域。 */
.shadow-actions {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 10px;
  margin-top: 8px;
  font-size: var(--fs-5);
}

/* --- 已安装表：技能/包名 | 来源 | 版本 | 目标 | 操作（合同 §8.5）---
   宽内容五列，窄内容收成三行；每个包内每个技能各一对目标开关。 */
.entity-card { container-type: inline-size; }
.skills-table { display: flex; flex-direction: column; }
.skills-table__head,
.skills-row {
  display: grid;
  /* 技能/包名 | 来源 | 版本 | 启用范围 | 操作。
     五列最小总宽 150+72+160+220+120 + 4×12(gap) = 770px：
     版本列 100 → 160px 才放得下 14px 的 `0.15.51` 与下一行 12px 的
     `内置 0.15.51 (6b545a7)`（原 100px 时 chip 直接向右穿到「启用范围」列）；
     来源列只有 `git` / `npm` / `本地`（约 45px），110 → 72px 足够，
     让出来的宽度给版本列，五列总最小宽仍比折叠断点窄 10px。 */
  grid-template-columns: minmax(150px, 1fr) 72px 160px 220px 120px;
  gap: 12px;
  align-items: start;
  min-width: 0;
}
.skills-table__head {
  min-height: 30px;
  padding: 2px 10px;
  margin-bottom: 4px;
  align-items: center;
  border-radius: var(--radius-control);
  background: var(--surface-sunken);
  border-bottom: 1px solid var(--border-soft);
  color: var(--text-muted);
  font-size: var(--fs-3);
  font-weight: 600;
}
.skills-row {
  min-height: 48px;
  padding: 11px 10px;
  border-radius: var(--radius-control);
  border-bottom: 1px dotted var(--border);
  transition: background-color 140ms ease;
}
.skills-row:hover { background: var(--overlay-faint); }
.skills-row:last-child { border-bottom: 0; }
.skills-row__main { min-width: 0; }
.skills-row__main .entity-head { flex-wrap: wrap; row-gap: 4px; }
.skills-row__main .entity-name { overflow-wrap: anywhere; }
.skills-row__origin {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px;
  min-width: 0;
}
/* 版本格竖排：上行 = 当前版本（+ 升级箭头 / 锁定），下行 = 内置快照 chip。
   横排时两者加起来约 260px，任何窄一点的版本列都会被 chip 撑破。 */
.skills-row__version {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 4px;
  min-width: 0;
}
.skills-version-main {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px;
  max-width: 100%;
  min-width: 0;
}
.skills-row__targets { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
/* 包级总开关（pstack）：摘要一行、DeepSeek / MiniMax 两枚总开关并排一行。 */
.skill-package-toggle {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.skill-package-summary {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px 6px;
  min-width: 0;
}
.skills-row__actions { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 4px; min-width: 0; }
.target-state { font-size: var(--fs-3); color: var(--text-muted); white-space: nowrap; }

/* 779px = 五列最小总宽 770px + 一点余量：再窄就折叠，避免 720–770px
   区间里五列被压到溢出（旧的 719px 断点在最小总宽之下，自己就漏了 51px）。 */
@container (max-width: 779px) {
  .skills-table__head { display: none; }
  .skills-row { grid-template-columns: minmax(0, 1fr) auto; }
  .skills-row__main { grid-column: 1; grid-row: 1; }
  .skills-row__actions { grid-column: 2; grid-row: 1; }
  .skills-row__origin { grid-column: 1; grid-row: 2; }
  /* 折叠态版本格在 `auto` 列里：不封顶的话超长版本串会把整列撑宽、挤掉名称列，
     chip 的 `max-width: 100%` 也跟着水涨船高。160px 与宽态版本列同档。 */
  .skills-row__version { grid-column: 2; grid-row: 2; align-items: flex-end; max-width: 160px; }
  .skills-row__targets { grid-column: 1 / -1; grid-row: 3; }
}
.skill-targets {
  display: inline-flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  min-width: 0;
}
.target-control {
  display: inline-flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px 6px;
  min-width: 0;
  padding: 3px 8px;
  border: 1px solid var(--border-soft);
  border-radius: 999px;
  background: var(--surface-sunken);
  transition: border-color 140ms ease, background-color 140ms ease;
}
.target-control:is(:hover, :focus-within) {
  border-color: var(--accent-line);
}
.target-control:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}
@media (prefers-reduced-motion: reduce) {
  .skills-row, .target-control { transition: none; }
}
.target-label {
  font-size: var(--fs-3);
}
/* 品牌词的颜色只由 theme.css 的 .minimax-wordmark 决定。同元素上的功能类带
   scoped 的 `[data-v]`，特异性比那一条高，顺手写 color 会把粉色盖回灰色。 */
.target-label:not(.minimax-wordmark):not(.deepseek-wordmark) {
  color: var(--text-secondary);
}
/* 多技能包才显示技能名：单技能包的包名已经说明了是哪一条，多写一遍只是噪音。 */
.target-name {
  color: var(--text-muted);
  font-size: var(--fs-4);
}

/* --- 社区资源卡（设计稿 2818-2820 行）------------------------------------
   稿子把这套画在全局 CSS 里，本页是唯一调用方，就留在 scoped——theme.css
   走的是反棘轮，只许下调。字号按本仓的正文基线（11–12px）而不是稿子按缩放
   画板算出来的 9–10px：稿子那些像素是设计稿整体缩到 1040 宽的结果，直接照抄
   会在真机上小到读不动。 */

/* 「社区在哪 + 这里没有什么」一行，按钮靠右。说明文字可省略：它是补充信息，
   完整句子不该撑破卡片。 */
.community-browse-row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: 12px;
  padding: 12px 14px;
  border-radius: var(--radius-card);
  background: var(--surface-sunken);
  box-shadow: inset 0 0 0 1px var(--border-soft);
  border-bottom: 0;
}
.community-resource-main {
  min-width: 0;
}

/* 卡内小节标题与它下面的说明：技能社区 / 手动安装两组各差一点点（说明一个省略、
   一个换行），但基线是同一条——分开写两遍，两处字号早晚会漂成不一样。
   标题用 flex：只有「手动安装」带 ⓘ，但让不带图标的也走 flex 不花钱。
   字号 12 → 15px（`--fs-subtitle`，2026-10-08 用户报「技能页没调整完」）：
   这一档与 `.card h3` 同档，12px 时它与上面那张卡的标题差了 5px，同一屏里
   「技能社区」读起来像正文而不是小节标题。 */
.community-title {
  display: flex;
  align-items: center;
  gap: 6px;
  color: var(--text);
  font-size: var(--fs-subtitle);
  font-weight: 650;
}
.community-meta {
  margin: 3px 0 0;
  color: var(--text-muted);
  font-size: var(--fs-5);
  line-height: 1.5;
}
.community-resource-meta {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* 手动安装：输入行复用全局 `.install-row`（`.el-input` 自动 flex:1）。 */
.community-install {
  position: relative;
  margin-top: 10px;
  padding-top: 10px;
  border-top: 0;
}

/* 社区与手动安装之间只画一道刻蚀线，两端收细与卡头一致。 */
.community-install::before {
  content: '';
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  height: 2px;
  background: var(--divider-strong);
  pointer-events: none;
  clip-path: polygon(0 50%, 20% 0, 80% 0, 100% 50%, 80% 100%, 20% 100%);
}

/* 异常处理说明。刻意用 warning 色标「异常时」：它说明的是出错后会发生什么，
   不是一条待办。左边一列固定宽度，右边吃剩余空间。 */
.skill-remediation-note {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  align-items: start;
  gap: 8px;
  margin-top: 12px;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--warning-fill) 40%, transparent);
  border: 1px solid color-mix(in srgb, var(--warning-line) 45%, transparent);
  border-left: 3px solid var(--warning);
  color: var(--text-secondary);
  font-size: var(--fs-3);
  line-height: 1.5;
}
.skill-remediation-note span:first-child {
  padding: 1px 6px;
  border-radius: 999px;
  background: var(--warning-fill);
  color: var(--warning);
  font-size: var(--fs-2);
  font-weight: 600;
}

</style>
