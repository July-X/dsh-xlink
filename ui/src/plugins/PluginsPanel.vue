<script setup>
// 一份完整插件清单：内置在前、自装在后，同一张表、同一套五列；每行按内核展示
// 真实接入状态——可操作的才给复选框；不预计接入的插件只留中性「—」，不给复选框
// （禁用的勾选框会被读成「能开但当前不可点」）。
import PageHeadIcon from '../shell/PageHeadIcon.vue';
import { mcodeExperience } from '../kernel/experience.js';
import { loadMcodeBuiltins, mcode, refreshMcodeStatus, checkMcodePonytailUpdate, upgradeMcodePonytail } from '../kernel/mcode.js';
import { computed, ref, watch } from 'vue';
import {
  Refresh,
  Switch,
  Delete,
  TopRight,
  Download,
  RefreshLeft,
  InfoFilled,
  WarningFilled,
  Warning,
  Grid,
} from '@element-plus/icons-vue';
import {
  pluginStore,
  installPlugin,
  precheckPlugin,
  setPrecheckEnabled,
  updatePlugin,
  setPluginMode,
  resolvePluginQuarantine,
  syncPlugins,
  uninstallPlugin,
  checkPluginUpdates,
} from './plugins.js';
import { pendingRecommended, isRecommended } from './recommended.js';
import { originLabel, tildePath } from '../shell/labels.js';
import {
  builtinStore,
  builtinDegradedNote,
  builtinStateText,
  builtinStateTip,
  builtinUpstreamShortText,
  builtinUpstreamText,
  checkBuiltinUpstream,
  loadBuiltinStatus,
  toggleBuiltin,
} from './builtin.js';
import OpenaiAccountActions from './OpenaiAccountActions.vue';
import MinimaxPluginTarget from './MinimaxPluginTarget.vue';
import { globalBusy, isLoading, withLoading } from '../shell/loading.js';
import { openExternalLink } from '../shell/notify.js';
import { store } from '../store.js';

const view = computed(() => pluginStore.view);
// MiniMax 目标入口跟「体验 MiniMax」开关走，不跟随当前工作台筛选清单。

// 安装预检开关。默认开启（后端 `plugin_precheck` 为 null 时按 true 解释），
// 关掉后「安装」不再起临时内核——用户明确表示信任这个来源时才需要。
//
// 键名是 **snake_case**：Rust 的 `Settings` 只挂了 `#[serde(default)]`、没有
// `rename_all = "camelCase"`，而它同时还要按原样读写磁盘上的 settings.json，
// 改名会连持久化格式一起改。读成 `pluginPrecheck` 时拿到的是 undefined，
// 判据里的「undefined 按 true 解释」正好把它变成**恒真**——开关点了没反应，
// 而且目录里每条插件的「预检并安装」也跟着一直走预检那一条路。
const precheckOn = computed(() => {
  const value = store.view && store.view.settings && store.view.settings.plugin_precheck;
  return value === undefined || value === null ? true : !!value;
});

const precheckBusy = ref(false);

// 手动安装的唯一动作入口：输入框回车与「预检并安装 / 安装」按钮都走这里。
// 空输入由 installPlugin / precheckPlugin 自己的守卫提示，按钮另做 disabled。
function installFromSpec() {
  return precheckOn.value ? precheckPlugin('') : installPlugin('');
}

// 内置推荐插件的「安装」：不带版本号，后端按 npm 的 dist-tags.latest 解析最新版；
// 预检开关与手动安装共用同一条口径。
function installRecommended(plugin) {
  return precheckOn.value ? precheckPlugin(plugin.name) : installPlugin(plugin.name);
}

async function togglePrecheck(value) {
  precheckBusy.value = true;
  try {
    await setPrecheckEnabled(value);
  } finally {
    precheckBusy.value = false;
  }
}

// 内置插件：随应用交付，不进社区中央库。状态常驻这些行；启停开关的
// 「内核运行中不能改」由后端按实例级判据拒绝，UI 不预判（预判一份就是
// 第二份判据，会和后端漂移）。
//
// **显示名与说明文案全部来自后端**（`displayName` / `summary` / `note`，
// 见 `plugins/builtin/builtins.rs` 的登记表）：前端组件里抄一份的话，改名要
// 同时想起两个地方，而抄的那份不参与任何 Rust 侧测试。`hasAccountCard` 同理——
// 「要不要在工作台里画账户卡」是插件自己的能力，由后端说，模板只画拿到的。
const builtinList = computed(() => builtinStore.list || []);

// 当前内核的社区插件行：与内置行同表，内置在前、自装在后。
const communityRows = computed(() => (view.value && view.value.rows) || []);

// 还没安装的内置推荐插件：列表先于状态到达时留着空，不先闪一行「安装」。
const recommendedRows = computed(() => (view.value ? pendingRecommended(view.value.rows) : []));

function reloadTargets() {
  return withLoading('pluginTargets', () => Promise.all([
    loadBuiltinStatus(),
    ...(mcodeExperience.value ? [refreshMcodeStatus(), loadMcodeBuiltins()] : []),
  ]));
}
// 体验偏好可能在首个 get_status 之后才到：只做 onMounted 一次会让 MiniMax
// 目标列出现而 catalog / 状态为空。跟偏好走，开启时补拉一次。
watch(mcodeExperience, () => reloadTargets(), { immediate: true });

// 内置插件行只有一枚「检查更新」，它更新的是**上游 Ponytail 本身**，不是两个
// 内核各一份的接入层。MiniMax 侧因此不再挂第二枚更新按钮：同一次检查在 MiniMax
// 的 Ponytail 已启用、工作台已停止时，把同一份上游内容一并应用过去；运行中
// （需先停止）不能替换实例里的插件文件，等停止后再点这一枚即可。
async function checkBuiltinUpstreamAll(builtin) {
  await checkBuiltinUpstream(builtin.id);
  if (builtin.id !== 'ponytail' || !mcodeExperience.value) return;
  const mcodeView = mcode.view;
  if (!mcode.view?.instance_id || !mcodeView.ponytail_enabled || mcodeView.ponytail_error || mcodeView.running || mcodeView.stop_required || mcode.error) return;
  if (!(await checkMcodePonytailUpdate())) return;
  if (mcode.ponytailUpdate?.update_available) await upgradeMcodePonytail();
}

// 存储位置与生效规则原本占整整一段正文（窄窗口下换行成两三行），收进卡片头左
// 侧的小图标气泡里——与技能页保持一致；下方各区块标题自身即可承担章节名，
// 卡片头不再单独挂「已安装」标题。
// 存储位置读后端返回的真实路径（`PluginStatus.store_root`），与技能页的
// `storeTip` 同一做法。此前这里写死 `~/.dsh-xlink/dsh-plugins/`——那是
// legacy 路径，`store_relocate` 早已把中央库整体搬进 `plugins/dsh/`，用户
// 照着提示去找会找到一个不存在的目录。同一份路径在 `paths.rs` 与 Vue 里各写
// 一遍，前端那份不参与编译也不会报错，只能靠人看出来。
const installTip = computed(() => {
  const store = tildePath(view.value && view.value.store_root) || '~/.dsh-xlink/plugins/dsh/';
  return (
    '插件统一存放在 ' + store +
    '，切换内核版本无需重装。勾选内置插件对应的工作台即可启用，取消勾选仅停用（保留配置与账号）。手动安装目前仅支持 DeepSeek，安装后重启工作台生效。'
  );
});

// 第三方来源免责提示的文案。提到常量而不是写在模板里：它是「标题旁那个
// ⚠ 是什么」的答案，tooltip 的 `content` 与图标的可访问名（`aria-label`）要用
// 同一份字符串——两处各写一遍，改了其中一处就会出现「图标说有提示，读屏说没提示」。
const THIRD_PARTY_NOTICE = '第三方插件由社区提供，本工具不对其安全性负责，请自行甄别。';
const PAGE_DESC = '查看内置插件，手动安装插件，并管理各内核已安装插件的更新与同步。';

// 预检开关的说明。必须写清「预检到底验了什么、没验什么」——用户把它当成
// 安全保证是最危险的误解：它只覆盖内核启动阶段，页面加载后的运行时异常
// 仍由工作台窗口的健康自检负责。
//
// **分成四句而不是一整段**（2026-10-10 用户报「tooltip 要缩减、换行显示、
// 注意宽度控制」）：一整段 100 多字会被 EP 按容器宽度硬折，行尾随时断在
// 「进程存活、端口」这种词的中间，读起来像一句被拦腰截断的话。按语义断成
// 四句之后，即便宽度受限，断点也只会落在句号上——**换行这件事交给宽度控制，
// 但断在哪由文案决定**。段内不再用 `\n`：EP 的 `content` 是纯文本，
// 换行符不会生效（要真换行得走默认插槽塞元素，那是另一套结构）。
const precheckTip =
  '开启后，安装前会先在临时环境中试装并尝试启动工作台，确认正常后再由你决定是否安装。' +
  '注意：临时环境仅隔离目录，并非系统级安全沙盒；插件自身的安装或构建脚本仍会以当前用户权限运行。' +
  '检查仅覆盖安装与启动阶段，不含工作台打开后的页面异常。';

// --- 当前内核插件行的展示函数 ---

function quarantineNote(row) {
  const reason = String(row.quarantined.reason || '');
  return '已隔离：' + (reason.length > 60 ? reason.slice(0, 57) + '…' : reason);
}

// 待同步 / 待接线的原因：只在有活动内核时才成立（没有内核时状态 chip 已经
// 说明「无活动内核」），返回文案用于状态格里的警示点 tooltip。
function syncWarning(row) {
  if (!view.value || !view.value.active_kernel) return '';
  if (!row.synced) return '待同步：当前内核中的插件版本与插件库不一致，请点击右上角「同步内核」修复';
  if (!row.wired) return '未生效：当前内核配置尚未加载该插件，请点击右上角「同步内核」修复';
  return '';
}

// 当前物化模式：活动核心里已落地时以实际模式为准，否则回落到中央库记录的
// 期望模式（此时 actual_mode 为空，旧 UI 在这种情况下不显示任何模式标签）。
function currentMode(row) {
  if (row.synced && row.actual_mode) return row.actual_mode;
  return row.desired_mode === 'copy' ? 'copy' : 'link';
}

function modeTip(row) {
  return currentMode(row) === 'link'
    ? '当前为链接模式（共享插件库文件，省空间），点击切换为复制模式'
    : '当前为复制模式（独立拷贝到内核目录，兼容性更好），点击切换为链接模式';
}

function togglePluginMode(row) {
  // 每个按钮绑自己的 key（P2-10，与 OverviewPanel 的 P2-42 同一条约定）：
  // 用全局 `globalBusy` 当 loading 会让列表里**每一行**的模式徽章在任何长任务
  // 期间一起转圈并被禁用，看起来像每行都在切模式，也拿不到自己的进度语义。
  return withLoading('pluginMode:' + row.id, () =>
    setPluginMode(row.id, currentMode(row) === 'link' ? 'copy' : 'link')
  );
}


// 描述性文案收进 tooltip：同步/更新的作用范围不常驻界面，避免把列表铺成说明文
// （用户 2026-10-31 要求）。
const installActionsTip =
  '「同步内核」会将手动安装的插件重新应用到所有已安装内核；「检查更新」仅检查手动安装的插件。';
</script>

<template>
  <section class="panel">
    <!-- 第三方来源的免责提示：原先是页头下面一条整宽的 notice 条。2026-10-07
         用户要求收成标题旁的警告图标 —— 那条文案只有一句、不含任何随状态变化
         的信息，却常驻占掉一整行，把真正的页头内容（插件管理那排控件）往下挤；
         而它的**语境**就是「插件」这个标题本身，图标挂在标题旁边反而更贴。
         触发方式用 hover 而不是常驻：免责提示要能被主动读到，但不要求它在用户
         没问的时候一直占屏。`role="note"` 换成 `tabindex="0"`——原先 div 是
         纯展示，读屏能过；现在是可聚焦的触发元素，键盘要够得着，
         否则 hover-only 的信息对键盘用户就是不存在。 -->
    <div class="page-head">
      <!-- 标题行外面还要再包一层 `div.page-head__text`：`.page-head` 是 `space-between` 的
           flex 行，标题与说明必须同属一个子项，否则说明会被当成右侧的「动作」
           顶到页面右缘去。六个页面共用这个结构，别只改这一个。 -->
      <div class="page-head__text"><PageHeadIcon :page="'plugins'" />
        <div class="page-title-row">
          <h1 class="page-title">插件</h1>
          <el-tooltip placement="top" effect="dark" :content="THIRD_PARTY_NOTICE">
            <el-icon
              class="head-tip-icon head-tip-icon--warning"
              tabindex="0"
              role="note"
              :aria-label="THIRD_PARTY_NOTICE"
            ><Warning /></el-icon>
          </el-tooltip>
        </div>
        <el-tooltip placement="bottom-start" effect="dark" :content="PAGE_DESC">
          <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="PAGE_DESC"><InfoFilled /></el-icon>
        </el-tooltip>
      </div>
    </div>
    <div class="card entity-card">
      <div class="card-head plugin-card-head">
        <h2 class="plugin-card-title">
          <span class="card-title-icon" aria-hidden="true"><el-icon><Grid /></el-icon></span>
          <span>插件管理</span>

          <el-tooltip placement="top" effect="dark" :content="installTip">
            <el-icon class="head-tip-icon"><InfoFilled /></el-icon>
          </el-tooltip>
        </h2>
        <!-- 安装插件整合在卡头里，不再占列表下方；宽屏与标题、维护动作同一行，
             窄宽度时整行落到第二行。安装入口只保留输入框与按钮，不再重复标题。 -->
        <section class="plugin-install-panel">
          <div class="install-row">
            <el-input
              v-model="pluginStore.spec"
              placeholder="仅支持符合 DeepSeek 规范的 npm 插件 · 例如 @scope/pkg 或 @scope/pkg@版本"
              spellcheck="false"
              clearable
              @keyup.enter="installFromSpec"
            >
              <template #suffix>
                <span
                  class="muted"
                  :title="precheckOn ? '按 Enter 先检查兼容性，确认后再安装' : '按 Enter 开始安装'"
                  >↵</span
                >
              </template>
            </el-input>
            <!-- 显式按钮与回车走同一个函数：动作不再藏在一次按键里。长任务由
                 withProgress 表达在途状态，按钮不挂假 loading。 -->
            <el-button
              class="btn-action"
              type="primary"
              :disabled="globalBusy || !pluginStore.spec.trim()"
              @click="installFromSpec"
            >
              {{ precheckOn ? '安装前检查并安装' : '安装' }}
            </el-button>
          </div>
        </section>
        <!-- 列表标题右侧：兼容性检查与只作用于自装插件的同步 / 检查更新。
             空间不足时整组换行，不挤标题。 -->
        <div class="plugin-head-actions">
          <div class="plugin-precheck-pill">
            <el-switch
              :model-value="precheckOn"
              :loading="precheckBusy"
              :disabled="globalBusy"
              inline-prompt
              active-text="安装前检查"
              inactive-text="直装"
              @update:model-value="togglePrecheck"
            />
            <el-tooltip placement="top" :show-after="80" effect="dark" :content="precheckTip">
              <el-icon class="head-tip-icon" :aria-label="precheckTip" tabindex="0">
                <InfoFilled />
              </el-icon>
            </el-tooltip>
          </div>
          <span class="plugin-head-action-btns">
            <el-button size="small" :icon="Switch" :disabled="globalBusy" @click="syncPlugins">
              同步内核
            </el-button>
            <el-button
              size="small"
              :icon="Refresh"
              :loading="isLoading('checkPluginUpdates')"
              :disabled="globalBusy"
              @click="checkPluginUpdates({ busy: true, toastOnUpdates: true })"
            >
              检查更新
            </el-button>
          </span>
          <el-tooltip placement="top" effect="dark" :content="installActionsTip">
            <el-icon class="head-tip-icon" :aria-label="installActionsTip" tabindex="0">
              <InfoFilled />
            </el-icon>
          </el-tooltip>
        </div>
      </div>
      <el-alert
        v-if="view && view.warning"
        :title="view.warning + '（可在概览页「运行日志」查看详情）'"
        type="warning"
        :closable="false"
        show-icon
      />

      <el-alert v-if="builtinStore.error" type="error" :closable="false" :title="'DeepSeek 插件状态读取失败：' + builtinStore.error" />
      <el-alert v-if="mcodeExperience && (mcode.error || mcode.catalogError)" type="error" :closable="false" :title="'MiniMax 状态读取失败：' + (mcode.error || mcode.catalogError)" />
      <el-button v-if="builtinStore.error || (mcodeExperience && (mcode.error || mcode.catalogError))"
        :loading="isLoading('pluginTargets')" :disabled="globalBusy" @click="reloadTargets">重新读取状态</el-button>

      <!-- 统一列表（2026-11-10 用户明确要求）：内置在前、自装在后，同一张表。
           名称列吃掉余量，状态 / 版本与两个内核目标列、操作列按内容收窄并成组
           靠右，不再用 1fr 把状态列撑成一大块空白（2026-12-05 所有者反馈）。
           内容宽 ≤927 时改为两行，不隐藏任何一个内核列。
           自装为 0 时只剩内置行，不再画「暂无自装插件」空框。 -->
      <div class="plugin-table" :class="{ 'has-minimax': mcodeExperience }">
        <div class="plugin-table-head">
          <span>名称及用途</span>
          <span>状态与版本</span>
          <span><span class="deepseek-wordmark">DeepSeek</span></span>
          <span v-if="mcodeExperience"><span class="minimax-wordmark">MiniMax</span></span>
          <span>操作</span>
        </div>
        <div class="entity-list">
          <!-- 内置插件行（随应用交付，不进社区中央库）：文案与能力全部来自后端。
               内置插件不止一个，所以是 v-for；按 id 取状态，不许退化成「第一项」。 -->
          <div
            v-for="builtin in builtinList"
            :key="'builtin:' + builtin.id"
            class="entity-row plugin-row builtin-row"
          >
            <div class="plugin-name-cell">
              <span class="entity-name" :title="builtin.displayName">{{ builtin.displayName }}</span>
              <el-tooltip placement="top" effect="dark" :content="builtin.note">
                <el-icon class="head-tip-icon" :aria-label="builtin.note" tabindex="0"
                  ><InfoFilled /></el-icon>
              </el-tooltip>
              <span
                class="plugin-seal plugin-seal--builtin"
                role="img"
                aria-label="内置插件"
                title="内置插件"
              >内置</span>
            </div>
            <div class="plugin-status-cell">
              <el-tooltip placement="top" :show-after="80" effect="dark" :content="builtinStateTip(builtin)">
                <span
                  class="plugin-status-text"
                  :class="builtin.stateError ? 'is-warn' : builtin.requestedEnabled ? 'is-on' : 'is-off'"
                  :aria-label="builtinStateTip(builtin)"
                  tabindex="0"
                >{{ builtinStateText(builtin) }}</span>
              </el-tooltip>
              <!-- 本内核版本不带某个**可选** peer 时多一枚 ⚠：插件装得上、技能照常
                   注册，只是少一项能力。文案由后端下发（`missingPeers[].note`），
                   前端不拼——拼一份就与登记表漂移。 -->
              <el-tooltip
                v-if="builtinDegradedNote(builtin)"
                placement="top"
                effect="dark"
                :content="builtinDegradedNote(builtin)"
              >
                <el-icon
                  class="head-tip-icon head-tip-icon--warning"
                  :aria-label="builtinDegradedNote(builtin)"
                  tabindex="0"
                  ><WarningFilled
                /></el-icon>
              </el-tooltip>
              <!-- 有上游的插件（ponytail）显示版本号：它不在任何一个已有字段里，
                   「我用的到底是哪一版」是这类插件最常被问的问题。 -->
              <el-tooltip v-if="builtin.upstream" placement="top" effect="dark"
                :content="builtinUpstreamText(builtin)">
                <span
                  class="plugin-version"
                  :aria-label="builtinUpstreamText(builtin)"
                  tabindex="0"
                >{{ builtinUpstreamShortText(builtin) }}</span>
              </el-tooltip>
            </div>
            <div class="plugin-target-cell">
              <el-checkbox
                size="small"
                :model-value="builtin.requestedEnabled"
                :disabled="globalBusy || isLoading('builtinToggle:' + builtin.id) || !!builtinStore.error || !builtin.pluginSourceAvailable || !!builtin.stateError"
                :aria-label="'DeepSeek 启用或停用 ' + builtin.displayName"
                @change="(value) => toggleBuiltin(builtin.id, value)"
              ><span class="deepseek-wordmark">{{ isLoading('builtinToggle:' + builtin.id) ? 'DeepSeek · 处理中' : 'DeepSeek' }}</span></el-checkbox>
            </div>
            <!-- MiniMax 目标控件自带 `v-if="mcodeExperience"`：体验关着时整列都没渲染，
                 不会在表里留下一个「可用但没勾」的空白格。 -->
            <MinimaxPluginTarget v-if="mcodeExperience" :plugin-id="builtin.id" :name="builtin.displayName" />
            <div class="plugin-ops-cell">
              <OpenaiAccountActions v-if="builtin.hasAccountCard" :plugin-view="builtin" />
              <!-- 记忆权限统一在记忆页修改：这一行只给一个入口。 -->
              <el-button v-if="builtin.id === 'memory'" size="small" plain @click="store.activePanel = 'memory'">记忆设置</el-button>
              <el-button
                v-if="builtin.upstream"
                size="small"
                plain
                :disabled="globalBusy"
                :loading="isLoading('builtinUpstream:' + builtin.id)"
                :aria-label="'检查 ' + builtin.displayName + ' 的上游更新'"
                @click="checkBuiltinUpstreamAll(builtin)"
              >
                检查更新
              </el-button>
              <span v-if="!builtin.hasAccountCard && !builtin.upstream && builtin.id !== 'memory'" class="plugin-none">—</span>
            </div>
          </div>

          <!-- 内置推荐插件：不随包分发，未安装时留一行「安装」；装上后并入下方自装行、
               来源火漆印改挂「推荐」，不重复画两行。点安装走现有预检 / 安装流程。 -->
          <div
            v-for="plugin in recommendedRows"
            :key="'recommended:' + plugin.name"
            class="entity-row plugin-row recommended-row"
          >
            <div class="plugin-name-cell">
              <span class="entity-name" :title="plugin.name">{{ plugin.name }}</span>
              <el-tooltip placement="top" effect="dark" :content="plugin.summary">
                <el-icon class="head-tip-icon" :aria-label="plugin.summary" tabindex="0"
                  ><InfoFilled /></el-icon>
              </el-tooltip>
              <span
                class="plugin-seal plugin-seal--recommended"
                role="img"
                aria-label="内置推荐插件，从 npm 安装最新版"
                title="内置推荐插件 · 从 npm 安装最新版"
              >推荐</span>
            </div>
            <div class="plugin-status-cell">
              <span class="plugin-status-text">未安装</span>
            </div>
            <div class="plugin-target-cell">
              <span class="plugin-none" aria-label="尚未安装到 DeepSeek">—</span>
            </div>
            <MinimaxPluginTarget v-if="mcodeExperience" :plugin-id="'recommended:' + plugin.name" :name="plugin.name" />
            <div class="plugin-ops-cell">
              <el-button
                size="small"
                type="primary"
                plain
                :disabled="globalBusy"
                :title="'从 npm 安装 ' + plugin.name + ' 的最新版'"
                :aria-label="'安装 ' + plugin.name + '（npm 最新版）'"
                @click="installRecommended(plugin)"
              >{{ precheckOn ? '安装前检查并安装' : '安装' }}</el-button>
            </div>
          </div>

          <!-- 首次状态未返回时显示骨架：view===null 是「加载中」而不是
               「尚未安装」，画成空态会让用户以为插件全丢了。 -->
          <template v-if="!view">
            <div v-for="i in 2" :key="'skeleton-' + i" class="entity-row plugin-row plugin-row--skeleton">
              <el-skeleton :rows="1" animated style="width: 55%" />
            </div>
          </template>

          <!-- 自装插件行（DSH 中央库）：紧接内置行、同一张表。
               自装 DeepSeek 目前只有只读的「已安装」状态——没有通用停用动作，
               取消勾选绝不可调用卸载；移除仍只走右侧卸载按钮 + 确认。 -->
          <div
            v-for="row in view ? view.rows : []"
            :key="'community:' + row.id"
            class="entity-row plugin-row"
            :class="{ 'is-warn': !!row.quarantined }"
          >
            <div class="plugin-name-cell">
              <span class="entity-name" :title="row.name">{{ row.name }}</span>
              <el-tooltip v-if="row.description" placement="top" effect="dark" :content="row.description">
                <el-icon class="head-tip-icon" :aria-label="row.description" tabindex="0"
                  ><InfoFilled /></el-icon>
              </el-tooltip>
              <span
                class="plugin-seal"
                :class="isRecommended(row.name, row.origin) ? 'plugin-seal--recommended' : 'plugin-seal--third'"
                role="img"
                :aria-label="(isRecommended(row.name, row.origin) ? '内置推荐插件，来源 ' : '第三方插件，来源 ') + originLabel(row.origin)"
                :title="(isRecommended(row.name, row.origin) ? '内置推荐插件 · 来源：' : '第三方插件 · 来源：') + originLabel(row.origin)"
              >{{ isRecommended(row.name, row.origin) ? '推荐' : '三方' }}</span>
            </div>
            <div class="plugin-status-cell">
              <el-tooltip v-if="row.quarantined" placement="top" effect="dark" :content="quarantineNote(row)">
                <span class="entity-warn"><el-icon><WarningFilled /></el-icon> 已停用</span>
              </el-tooltip>
              <span class="plugin-version" :title="row.installed_version">{{ row.installed_version }}</span>
              <span v-if="row.latest_version" class="meta-upgrade" :title="'可更新到 ' + row.latest_version">→ {{ row.latest_version }}</span>
              <span v-if="row.pinned" class="meta-pinned">已锁定版本</span>
              <el-tag v-if="!view || !view.active_kernel" type="warning" size="small" effect="plain">无活动内核</el-tag>
              <el-tag v-else-if="row.synced && row.wired" type="success" size="small" effect="plain">已同步</el-tag>
              <!-- 待同步 / 待接线只在状态格里点一个警示点，原因走 tooltip。 -->
              <span v-if="syncWarning(row)" class="state-dot">
                <el-tooltip placement="top" effect="dark" :content="syncWarning(row)">
                  <el-icon><WarningFilled /></el-icon>
                </el-tooltip>
              </span>
            </div>
            <div class="plugin-target-cell">
              <el-tooltip placement="top" effect="dark" content="已安装到 DeepSeek；暂不支持单独停用，移除请用本行右侧的卸载按钮并确认。">
                <span class="target-control" tabindex="0" aria-label="已安装到 DeepSeek；移除需确认">
                  <el-tag size="small" type="info" effect="plain" aria-label="DeepSeek 已安装"><span class="deepseek-wordmark">DeepSeek</span></el-tag>
                  <span class="target-state" title="已安装到 DeepSeek">已安装</span>
                </span>
              </el-tooltip>
            </div>
            <MinimaxPluginTarget v-if="mcodeExperience" :plugin-id="'community:' + row.id" :name="row.name" />
            <div class="plugin-ops-cell entity-actions">
              <!-- 物化模式：徽章文案即当前模式，点击切到另一种。切换走
                   plugin_set_mode 长任务，状态以 row.desired_mode 为准，
                   命令完成刷新后才翻转（未落地时回落到中央库记录的模式）。 -->
              <el-tooltip placement="top" effect="dark" :content="modeTip(row)">
                <el-button
                  class="entity-mode"
                  :class="{ 'is-link': currentMode(row) === 'link' }"
                  size="small"
                  :loading="isLoading('pluginMode:' + row.id)"
                  :disabled="globalBusy"
                  @click="togglePluginMode(row)"
                >
                  {{ currentMode(row) === 'link' ? '链接' : '复制' }}
                </el-button>
              </el-tooltip>
              <el-tooltip v-if="row.quarantined" content="恢复启用" placement="top" effect="dark">
                <el-button
                  class="entity-action"
                  size="small"
                  circle
                  :icon="RefreshLeft"
                  :aria-label="'恢复启用 ' + row.name"
                  :title="'恢复启用 ' + row.name"
                  :disabled="globalBusy"
                  @click="resolvePluginQuarantine(row.id, 'enable')"
                />
              </el-tooltip>
              <el-tooltip v-if="row.latest_version && !row.pinned" :content="'更新到 ' + row.latest_version" placement="top" effect="dark">
                <el-button
                  class="entity-action entity-action-update"
                  size="small"
                  type="primary"
                  circle
                  :icon="Download"
                  :aria-label="'更新插件 ' + row.name + ' 到 ' + row.latest_version"
                  :title="'更新插件 ' + row.name + ' 到 ' + row.latest_version"
                  :disabled="globalBusy"
                  @click="updatePlugin(row.id)"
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
                :title="`确认卸载插件「${row.name}」？`"
                confirm-button-text="卸载"
                cancel-button-text="取消"
                width="240"
                @confirm="uninstallPlugin(row.id)"
              >
                <template #reference>
                  <el-button
                    class="entity-action entity-action-danger"
                    size="small"
                    circle
                    :icon="Delete"
                    :aria-label="'卸载插件 ' + row.name"
                    :title="'卸载插件 ' + row.name"
                    :disabled="globalBusy"
                  />
                </template>
              </el-popconfirm>
            </div>
          </div>
        </div>
      </div>

    </div>
  </section>
</template>

<style scoped>
/* 插件页专属样式：五列表与安装面板都是单页关注点，按 ui/AGENTS.md
   「单页专用样式留在 scoped」的约定放这里；theme.css 是反棘轮文件（只许下调），
   不再往全局加这些规则。选择器经 scoped 编译后自带 data-v 属性（(0,2,0) 起步），
   压得过 theme.css 的全局基线 (0,1,0)。 */

/* --- 五列表头与行 ---------------------------------------------------------
   2026-12-05 所有者反馈：状态列此前用 minmax(120px, 1fr) 吃掉所有余量，模型列与
   操作列被推到右缘，中间空出一大块。现在让**名称列**吃余量，其余四列按内容收窄：
   状态 / 版本 176、两个内核目标各 158、操作 216（均含左右各 8px 内边距）。
   右侧三列（两个目标 + 操作）因此贴在一起。五列最小总宽 928（≤927 两行），
   四列（MiniMax 关闭）最小总宽 770（≤769 两行）。体验关着时不渲染 MiniMax 列。 */
.plugin-table {
  container-type: inline-size;
  min-width: 0;
}

.plugin-table-head,
.plugin-row {
  grid-template-columns: minmax(220px, 1fr) 176px 158px 216px;
}

.plugin-table.has-minimax .plugin-table-head,
.plugin-table.has-minimax .plugin-row {
  grid-template-columns: minmax(220px, 1fr) 176px 158px 158px 216px;
}

.plugin-table-head {
  display: grid;
  align-items: center;
  min-height: 30px;
  padding: 2px 0;
  margin-bottom: 4px;
  border-radius: var(--radius-control);
  background: var(--surface-sunken);
  border-bottom: 1px solid var(--border-soft);
  color: var(--text-muted);
  font-size: var(--fs-3);
  font-weight: 600;
}

.plugin-table-head > span {
  padding: 0 8px;
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.plugin-table-head > span:last-child {
  text-align: right;
}

/* 行：网格覆盖 .entity-row 的 flex 布局，hover 底板与行分隔线仍由它提供。
   行高从 56 收到 48；内容仍按内容自然长高，不裁字。 */
.plugin-row {
  display: grid;
  align-items: center;
  gap: 0;
  padding: 0;
  min-height: 48px;
}

.plugin-row > * {
  padding: 6px 8px;
  min-width: 0;
}

/* 首次读取的骨架不参与五列：整行一条灰条即可。 */
.plugin-row--skeleton {
  display: block;
  padding: 10px 8px;
  min-height: 0;
}

/* --- 各列内容 -------------------------------------------------------------
   名称及用途：名称 + 用途 ⓘ + 「内置」徽标；自装行另带来源 chip。
   状态与版本：行内状态词、版本 / 升级、隔离与同步异常都在这一格。 */
.plugin-name-cell {
  display: flex;
  align-items: center;
  flex-wrap: nowrap;
  gap: 6px;
  min-width: 0;
}

.plugin-name-cell .entity-name {
  flex: 0 1 auto;
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  /* Kami 合同 §3.1：数据行 14px。 */
  font-size: var(--fs-5);
}

/* 名称被省略号收尾时，后面的 ⓘ / 来源火漆印仍要保持完整。 */
.plugin-name-cell > .head-tip-icon,
.plugin-name-cell > .plugin-seal {
  flex: none;
}

.plugin-status-cell {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 2px 6px;
  color: var(--text-secondary);
  font-size: var(--fs-4);
  line-height: 1.4;
}

.plugin-status-cell .el-tag {
  flex: none;
}

.plugin-status-text {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.plugin-status-text:is(.is-on, .is-warn, .is-off)::before {
  content: '';
  width: 6px;
  height: 6px;
  border-radius: 50%;
  flex: none;
  background: var(--text-muted);
}
.plugin-status-text.is-on::before { background: var(--success); }
.plugin-status-text.is-warn::before { background: var(--warning); }
.recommended-row {
  background: color-mix(in srgb, var(--accent-soft) 32%, transparent);
  border-radius: var(--radius-control);
}
.plugin-row.is-warn {
  background: color-mix(in srgb, var(--warning-fill) 32%, transparent);
}
.plugin-row:hover .plugin-seal {
  transform: rotate(-2deg) scale(1.06);
}
.plugin-precheck-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 2px 8px;
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-control);
  background: var(--surface-sunken);
}
@media (prefers-reduced-motion: reduce) {
  .plugin-seal { transition: none; }
  .plugin-row:hover .plugin-seal { transform: rotate(-5deg); }
}

.plugin-version {
  flex: 0 1 auto;
  min-width: 0;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: var(--fs-4);
}

/* --- 来源火漆印 ------------------------------------------------------------
   内置行在 v-for="builtinList" 上统一挂绿色「内置」印，自装行统一挂橙色「三方」印；
   不按插件 id 挑颜色。参考真实火漆印：不规则圆润蜡边、厚实凸起的边缘、凹下的圆形
   内盘与柔和反光。火漆是实体颜料，不随主题底色反转；两套主题共用同一组色值。文字压
   在较暗的内盘上（内置奶油白 / 三方深棕，对比度均 ≥4.5:1）。 */
.plugin-seal {
  position: relative;
  isolation: isolate;
  display: inline-grid;
  place-items: center;
  flex: none;
  width: 40px;
  height: 38px;
  border-radius: 44% 56% 48% 52% / 53% 45% 55% 47%;
  clip-path: path('M20 1.2 C22.7 1.2 25.8 2.3 27.9 3.7 C30.1 5.0 31.3 7.4 33.0 9.3 C34.8 11.2 37.2 12.8 38.2 15.1 C39.2 17.4 39.8 20.6 39.1 23.0 C38.4 25.4 36.2 27.7 34.3 29.5 C32.4 31.4 30.1 33.1 27.8 34.0 C25.4 34.9 22.6 34.8 20.0 34.8 C17.4 34.8 14.9 34.6 12.2 33.8 C9.7 33.1 6.1 32.3 4.4 30.5 C2.8 28.6 2.3 25.2 2.1 22.8 C1.9 20.2 2.4 17.7 3.1 15.4 C3.7 13.0 4.2 10.4 5.7 8.4 C7.2 6.5 9.8 5.0 12.1 3.7 C14.6 2.5 17.3 1.3 20 1.2 Z');
  filter: drop-shadow(0 2.5px 3px rgb(35 20 8 / 0.42));
  background:
    radial-gradient(ellipse 40% 30% at 28% 17%, rgb(255 255 245 / 0.65) 0, rgb(255 255 245 / 0) 100%),
    radial-gradient(ellipse 26% 18% at 73% 82%, rgb(255 248 225 / 0.30) 0, rgb(255 248 225 / 0) 100%),
    linear-gradient(146deg, var(--seal-hi, #8fdab1) 0%, var(--seal-mid, #3f9c6d) 44%, var(--seal-mid, #3f9c6d) 58%, var(--seal-lo, #164f35) 100%);
  box-shadow:
    inset 0 1.5px 1.5px rgb(255 255 240 / 0.54),
    inset 0 -2.5px 4.5px rgb(28 10 0 / 0.50),
    inset 2px 2px 3px rgb(255 255 240 / 0.22);
  color: var(--seal-ink, #072617);
  font-family: 'Kaiti SC', 'STKaiti', 'KaiTi', '楷体', 'BiauKai', 'DFKai-SB', serif;
  font-size: 11px;
  font-weight: 700;
  letter-spacing: 0.02em;
  line-height: 1;
  text-shadow: var(--seal-text-shadow, 0 1px 0 rgb(210 255 230 / 0.46), 0 -0.6px 0.6px rgb(4 22 12 / 0.45));
  transform: rotate(-5deg);
  transition: transform 180ms cubic-bezier(.2, .8, .2, 1);
  user-select: none;
}

.plugin-seal::before {
  content: '';
  position: absolute;
  inset: 5px;
  z-index: -1;
  border-radius: 50%;
  background: linear-gradient(146deg, var(--seal-center-hi, #66be8e) 0%, var(--seal-center-lo, #4ca375) 100%);
  box-shadow:
    inset 2px 2.5px 3.5px rgb(0 0 0 / 0.46),
    inset -1.5px -1.5px 2px rgb(255 255 255 / 0.42),
    0 0 0 1px rgb(0 0 0 / 0.22),
    0 1px 1.5px rgb(255 255 255 / 0.36);
  pointer-events: none;
}

.plugin-seal::after {
  content: '';
  position: absolute;
  inset: 7.5px;
  z-index: -1;
  border-radius: 50%;
  border: 1px solid rgb(0 0 0 / 0.16);
  box-shadow: 0 0.8px 0 rgb(255 255 255 / 0.34);
  pointer-events: none;
}

.plugin-seal--builtin {
  --seal-hi: #8fdab1;
  --seal-mid: #3f9c6d;
  --seal-lo: #164f35;
  --seal-center-hi: #66be8e;
  --seal-center-lo: #4ca375;
  --seal-ink: #072617;
  --seal-text-shadow: 0 1px 0 rgb(210 255 230 / 0.46), 0 -0.6px 0.6px rgb(4 22 12 / 0.45);
}

.plugin-seal--third {
  --seal-hi: #ffd88a;
  --seal-mid: #e6862e;
  --seal-lo: #9c3f09;
  --seal-center-hi: #f2a452;
  --seal-center-lo: #d98332;
  --seal-ink: #2b0f02;
  --seal-text-shadow: 0 1px 0 rgb(255 236 196 / 0.52), 0 -0.6px 0.6px rgb(43 15 2 / 0.42);
}

/* 内置推荐：蓝色火漆，与随包交付的绿色「内置」和自装的橙色「三方」区分。 */
.plugin-seal--recommended {
  --seal-hi: #b5d8f8;
  --seal-mid: #4a89c7;
  --seal-lo: #173d68;
  --seal-center-hi: #79b2e6;
  --seal-center-lo: #5b96cf;
  --seal-ink: #081c36;
  --seal-text-shadow: 0 1px 0 rgb(220 240 255 / 0.50), 0 -0.6px 0.6px rgb(6 20 40 / 0.45);
}

.plugin-target-cell {
  display: flex;
  align-items: center;
  min-width: 0;
}

/* 自装行的只读 DeepSeek 目标：复选框 + 「已安装」短状态同行。 */
.plugin-target-cell .target-control {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
  flex-wrap: nowrap;
}

.plugin-target-cell .target-state {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-muted);
  font-size: var(--fs-3);
}

/* 操作列：同一行的多枚按钮横向排（gap 8），放不下时整齐换行；整组靠右，
   与表头「操作」同一条右缘。 */
.plugin-ops-cell {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  flex-wrap: wrap;
  gap: 8px;
}

.plugin-none {
  color: var(--text-muted);
  font-size: var(--fs-4);
}

/* --- 窄内容：两行对齐 -----------------------------------------------------
   五列（含 MiniMax）最小总宽 928：内容宽 ≥928 保持五列，≤927 改为两行；
   四列（MiniMax 关闭）最小总宽 770：内容宽 ≥770 保持四列，≤769 改为两行。
   两行模式第一排名称 + 状态 + 操作，第二排两个内核目标。第三列固定 216px，
   前两列按 1.8fr / 1fr 分配——每行都是独立 Grid，若第三列用 auto，按钮宽度
   不同会让状态列与 MiniMax 列逐行错位（2026-12-05 复审实测 82px）。 */
@container (max-width: 927px) {
  .plugin-table.has-minimax .plugin-table-head {
    display: none;
  }

  .plugin-table.has-minimax .plugin-row {
    grid-template-columns: minmax(0, 1.8fr) minmax(0, 1fr) 216px;
    grid-template-areas:
      'name status ops'
      'deepseek minimax minimax';
    row-gap: 2px;
  }

  .plugin-table.has-minimax .plugin-name-cell {
    grid-area: name;
  }

  .plugin-table.has-minimax .plugin-status-cell {
    grid-area: status;
  }

  .plugin-table.has-minimax .plugin-target-cell {
    grid-area: deepseek;
  }

  .plugin-table.has-minimax .plugin-row > .minimax-target {
    grid-area: minimax;
  }

  .plugin-table.has-minimax .plugin-ops-cell {
    grid-area: ops;
    align-self: center;
    min-width: 0;
  }
}

@container (max-width: 769px) {
  .plugin-table-head {
    display: none;
  }

  /* 四列模式：同一套固定第三列，名称与状态按比例分剩余宽度。 */
  .plugin-row {
    grid-template-columns: minmax(0, 1.8fr) minmax(0, 1fr) 216px;
    grid-template-areas:
      'name status ops'
      'deepseek deepseek deepseek';
    row-gap: 2px;
  }

  .plugin-name-cell {
    grid-area: name;
  }

  .plugin-status-cell {
    grid-area: status;
  }

  .plugin-target-cell {
    grid-area: deepseek;
  }

  .plugin-ops-cell {
    grid-area: ops;
    align-self: center;
    min-width: 0;
  }
}

/* 再窄一档：名称与操作左右排会让状态列压扁，状态与两个内核目标各占一整行；
   操作列仍固定 216px，按钮组右缘在所有行保持同一条线。 */
@container (max-width: 620px) {
  .plugin-row {
    grid-template-columns: minmax(0, 1fr) 216px;
    grid-template-areas:
      'name ops'
      'status status'
      'deepseek deepseek';
  }

  .plugin-table.has-minimax .plugin-row {
    grid-template-columns: minmax(0, 1fr) 216px;
    grid-template-areas:
      'name ops'
      'status status'
      'deepseek deepseek'
      'minimax minimax';
  }
}

/* --- 安装工具条（卡头内）--------------------------------------------------
   宽屏把安装入口嵌进标题与维护动作之间，不再空耗一行；内容窄于 1040px 时
   安装区整行落到第二行，避免输入框被压到不可用。 */
.plugin-card {
  container-type: inline-size;
}

.plugin-card-head {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  grid-template-areas: 'title install actions';
  align-items: center;
  gap: 10px 14px;
}

.plugin-card-title {
  grid-area: title;
  min-width: 0;
}

.plugin-install-panel {
  grid-area: install;
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px 14px;
  min-width: 0;
  padding: 0;
  border: 0;
  background: transparent;
}

.plugin-install-panel .install-row {
  flex: 1 1 320px;
  min-width: 0;
  margin-top: 0;
}

/* 卡头右侧：兼容性检查 + 自装范围的同步 / 检查更新。空间不足时整组换行。 */
.plugin-head-actions {
  grid-area: actions;
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  justify-content: flex-end;
}

.plugin-head-action-btns {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

@container (max-width: 1039px) {
  .plugin-card-head {
    grid-template-columns: minmax(0, 1fr) auto;
    grid-template-areas:
      'title actions'
      'install install';
  }
}
</style>
