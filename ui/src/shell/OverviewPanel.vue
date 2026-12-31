<script setup>
// 概览：当前内核状态、工作台启停单按钮状态机、首次运行引导、
// 外壳更新横幅与安装入口（手动检查在侧栏品牌区）以及启动容错横幅。
// 内核生命周期是实现细节，只暴露「打开/关闭工作台 / 打开/关闭官方对话」；
// 日志入口不在这里，在「系统健康 → 日志系统」那一行（ControlTower）。
// 「打开工作台窗口 / 打开官方对话窗口」在对应服务开启后作为次级入口从第二行动态浮现。
// 「当前内核」的 Node.js 行另带「重新检测」（探测本机环境，不改设置；MiniMax
// 页签下重探的是壳给 MiniMax 解析出的那份 Node）；Node 环境结论悬浮在卡标题旁的
// ℹ️ 上（原「桌面端设置」卡已并入这个 tooltip）。
// 活动版本徽标里的 tag 图标是刻意的：内核版本按 git tag 发版（tag 格式
// desktop-v<version>），标成「标签」比裸版本号贴切，也与「内核版本」页对得上。
//
// 2026-10-28 用户要求：套餐用量与模型用量详情聚合到侧栏新菜单「用量分析」，
// 概览只保留「今日用量」一个读数——本文件不再有切换到用量详情的按钮。
import PageHeadIcon from './PageHeadIcon.vue';
import FamilySwitch from '../kernel/FamilySwitch.vue';
import { mcodeExperience } from '../kernel/experience.js';
import { pageFamilies, selectPageFamily } from '../kernel/instance.js';
import {
  discardMcodeRunRecord,
  mcode,
  openMcode,
  refreshMcodeNode,
  refreshMcodeStatus,
  startMcode,
  stopMcode,
} from '../kernel/mcode.js';
import { computed, onMounted, ref, onUnmounted, watch } from 'vue';
import ControlTower from '../diagnostics/ControlTower.vue';
import {
  loadRecentRuns,
  openKernelStatusDiagnosis,
  openStartupDiagnosis,
} from '../diagnostics/diagnostics.js';
import {
  InfoFilled,
  TopRight,
  ChatDotRound,
  CircleClose,
  VideoPlay,
  VideoPause,
  Loading,
  Refresh,
  FolderOpened,
  Download,
  Delete,
  Box,
  Monitor,
  Warning,
  Connection,
  View,
  Tickets,
  TrendCharts,
  Trophy,
} from '@element-plus/icons-vue';
// 版本号这里原本还挂着一枚 Lucide Tag 图标（EP 的 PriceTag 在 11px 下糊成一团
// 黑点，认不出是「标签」）。2026-10-08 起概览这一处改为纯文字：设计稿的
// `.kernel-version` 没有前置图形，图形段加左右内边距还会把首字推离左缘。
// 本文件图标来自 `@element-plus/icons-vue`；今日模型用量 Top 3 的奖杯图标
// 也复用 EP 的 Trophy，以金 / 银 / 铜三档区分名次。
import {
  store,
  showIncident,
  startWorkbench,
  stopWorkbench,
  openHarnessWindow,
  toggleOfficialChat,
  openOfficialChatWindow,
  openDataDir,
  installShellUpdate,
  installLatestRelease,
  checkUpdates,
  installNode,
  detectNode,
} from '../store.js';
import { progress } from './progress.js';
import { globalBusy, isLoading, withLoading } from './loading.js';
import {
  loadUsageSummary,
  setUsageAutoRefresh,
  usageSummary as usage,
  formatTokens,
  formatPercent,
  modelColor,
  todayTopModels,
  todayUsage,
  RETENTION_DAYS,
} from '../usage/usage.js';
import {
  incidentBannerTitle,
  incidentDestination,
  incidentDestinationLabel,
  incidentPriorCrashText,
  incidentRunId,
} from '../incidents/incidents.js';
import { tildePath } from './labels.js';

// 进度窗口是全局的（任何长任务都会让它可见），按钮的加载态必须绑定自己的
// key，否则任何别的长任务都会让这个按钮转圈（P2-42）。
const onInstallNode = () => withLoading('installNode', () => installNode());

// 模型用量（今日）：进入概览页就拉一次（60s 内复用，后端另有 90s 扫描
// 新鲜度窗口——必须大于这里的 60s，否则每次轮询都穿透它去全量扫描，
// 见 usage/local.rs 的 FRESH_SCAN_INTERVAL_MS）；原始值与 90 天保留策略
// 进 tooltip。
onMounted(() => {
  loadUsageSummary();
  // 控制塔的「最近操作」读这条记录。它是纯本地读取（后端只读索引文件），
  // 不发网络请求，失败也只是这块显示「暂无」，因此不参与概览的慢网兜底。
  loadRecentRuns(null);
  // 挂载期间定期对账：此前这张卡片只在挂载时拉一次就再也不更新，而独立的
  // 「模型用量」窗口每次打开都重扫还带手动刷新——同一份统计于是长期对不上。
  setUsageAutoRefresh(true);
});
onUnmounted(() => setUsageAutoRefresh(false));
// 「今日」只走 usage.js 的 todayUsage（后端按本地日历日精确匹配的
// today_tokens / today_requests），不在这里按 days 再找一天——概览与用量分析
// 页必须显示同一份数。Top 3 同样来自后端 today_models，前端只取前三条并算占比。
// 分段控件要同时显示两套工作台状态，MiniMax 的轮询因此跟体验开关走、不跟
// 「选中了谁」走：未选中的那一侧也得是新鲜的。
const MCODE_STATUS_INTERVAL_MS = 5000;
const today = computed(() => todayUsage(usage.data));
const todayRows = computed(() => {
  const total = today.value.tokens;
  return todayTopModels(usage.data, 3).map((model, index) => {
    const share = total > 0 ? model.tokens / total : 0;
    return {
      ...model,
      tokensText: formatTokens(model.tokens),
      shareText: formatPercent(share),
      sharePercent: share * 100,
      color: modelColor(index),
    };
  });
});
const TOP_RANKS = [
  { label: '冠军', color: 'var(--medal-gold)' },
  { label: '亚军', color: 'var(--medal-silver)' },
  { label: '季军', color: 'var(--medal-bronze)' },
];
const usageDayText = computed(() => (usage.data ? formatTokens(today.value.tokens) + ' tokens' : '—'));
// 数据是异步到达的：tooltip 也要跟着摘要走。这张卡两个内核共用——读的是壳自己
// 记的模型用量账，MiniMax 工作台自身的用量还没接入，那句说明只在体验开启时挂到
// tooltip 上，卡片本身不按内核分叉。
const usageDayTip = computed(() => {
  const tip = usage.data
    ? `今日共 ${today.value.tokens} tokens（${today.value.requests} 次请求），仅保留最近 ${RETENTION_DAYS} 天记录。`
    : `统计今日的模型用量，仅保留最近 ${RETENTION_DAYS} 天记录。`;
  return mcodeExperience.value
    ? tip + '暂不含 MiniMax 用量。'
    : tip;
});
const usageTodayRequestsText = computed(() => `${today.value.requests} 次请求`);

const kernel = computed(() => store.view && store.view.kernel);
const node = computed(() => store.view && store.view.node);

// 概览页只有一份骨架：切 tab 换的是数据与可用动作，不是整张卡（2026-11-07 用户
// 要求共用页面只变数据与少量字段）。MiniMax 这一路常读自己的状态；控制塔与今日
// 用量仍只有 DSH 的数据源，见模板里的注释。
// 内核选择每页一份：这一页切内核只改这一页（2026-11-07 用户要求）。
const family = computed(() => pageFamilies.overview);
const isMcode = computed(() => mcodeExperience.value && family.value === 'mcode');
function pickFamily(id) {
  return selectPageFamily('overview', id);
}
const mcodeView = computed(() => mcode.view);
const mcodeBusy = computed(
  () =>
    globalBusy.value ||
    mcode.loading ||
    isLoading('openMcode') ||
    isLoading('stopMcode') ||
    isLoading('discardMcodeRunRecord'),
);

let mcodeStatusTimer;
// 两套工作台状态都要新：轮询只跟体验开关走，不跟「选中了谁」走。未选中
// MiniMax 时它的状态照样每 5s 更新；体验关着时不为看不见的入口发请求。
watch(
  mcodeExperience,
  (enabled) => {
    clearInterval(mcodeStatusTimer);
    mcodeStatusTimer = null;
    if (!enabled) return;
    refreshMcodeStatus();
    mcodeStatusTimer = setInterval(() => {
      if (!globalBusy.value) refreshMcodeStatus();
    }, MCODE_STATUS_INTERVAL_MS);
  },
  { immediate: true },
);
onUnmounted(() => clearInterval(mcodeStatusTimer));

// 「重新检测」（由设置页搬来）探测的是本机环境，而 detect_node 不会让 Rust 侧的状态
// 缓存失效，所以探测结果就地覆盖 Node 两处显示；离开概览页再回来即回到状态里的值。
const detectedNode = ref(null);
// MiniMax 的 Node 是它自己的实例配置（`configured_node_path` 或壳的检测结果），
// 与 DSH 那两处显示同形，卡里的 Node 指标因此不必分叉。
const mcodeNode = computed(() => {
  if (!mcodeView.value) return null;
  // `nodeVersion` 是后端显式 rename 出来的 camelCase 字段；`node_path` 是默认
  // snake_case。两者别写成同一种风格（判据 ipc-fields 双向检查）。
  return mcodeView.value.nodeVersion
    ? { ok: true, path: mcodeView.value.node_path, version: mcodeView.value.nodeVersion, reason: '' }
    : { ok: false, path: mcodeView.value.node_path, version: '', reason: '未检测到可用版本的 Node.js' };
});
const shownNode = computed(() => (isMcode.value ? mcodeNode.value : detectedNode.value || node.value));

const running = computed(() => !!(kernel.value && kernel.value.running));
// 当前页签对应内核的工作台是否在跑：次级入口「工作台窗口」只在运行时淡入，
// 两个内核同一形状（2026-11-09 用户要求 MiniMax 也补上这枚）。
const workbenchRunning = computed(() =>
  isMcode.value ? !!mcodeView.value?.running : running.value,
);

// 运行状态胶囊（品牌区同款视觉）：运行中（绿）/ 已停止（红）/ 未安装（中性）。
const dshKernelStatus = computed(() => {
  const k = kernel.value;
  if (!k) return { text: '加载中…', cls: '' };
  if (k.running) return { text: '运行中', cls: 'ok' };
  if (k.active && k.active_installed) return { text: '已停止', cls: 'bad' };
  return { text: '未安装', cls: '' };
});
// 概览页头的分段控件同时汇报两套状态，MiniMax 这一侧不能等选中才读。
// 读不到（还没返回过 / 读取失败）给「未知」：画成「已停止」是在猜。
const mcodeKernelStatus = computed(() => {
  if (!mcodeExperience.value) return null;
  if (mcode.error || !mcodeView.value) return { text: '未知', cls: '' };
  const view = mcodeView.value;
  if (view.running) return { text: '运行中', cls: 'ok' };
  if (view.stale_pid || view.stop_required) return { text: '未正常停止', cls: 'bad' };
  return view.installed ? { text: '已停止', cls: 'bad' } : { text: '未安装', cls: '' };
});
const kernelStatus = computed(() => (isMcode.value ? mcodeKernelStatus.value : dshKernelStatus.value));
// 只给概览页的切换器传：另外两页的切换器只选数据源，不汇报运行状态。
const familyStatuses = computed(() => ({ dsh: dshKernelStatus.value, mcode: mcodeKernelStatus.value }));
const kernelVersionText = computed(() =>
  isMcode.value
    ? mcodeView.value?.package_version || '未安装'
    : (kernel.value && kernel.value.active) || '未选择',
);
const officialChatOpen = computed(() => !!(store.view && store.view.official_chat_open));
const canStart = computed(() => !!(kernel.value && kernel.value.active && kernel.value.active_installed));
const noKernel = computed(() => !!(kernel.value && (!kernel.value.installed || kernel.value.installed.length === 0)));

// 原先这里有 `kernelCaption`（卡头右侧的「DSH / default-dev」），2026-10-07
// 用户要求删除——它回答的是「这张卡在说哪个内核」，而卡里已经有一个 18px+ 的
// 活动内核版本号和它旁边的状态胶囊，族名与实例 id 在这里是把实现细节摆到了
// 第一屏。多实例是开发与过渡期的事实，绝大多数用户这台机器上只有一个实例。
//
// **这不是「顺手清死代码」**：它连着一条曾被门禁抓出来的教训，写在这里免得下次
// 又照着 `store.view.kernel` 写一遍——`KernelStatus` 结构体里既没有 `family`
// 也没有实例 id 字段（它的字段是 installed / active / active_installed …），
// 从 kernel 上读那个字段取到的是 undefined，而 `undefined || …` 会静默落到
// 下一个兜底分支。门禁 `check:invariants` 的 [ipc-fields] 项抓的就是这个。
//
// 要看实例上下文，插件页的「所有实例」逐条列着 `族名 · 实例 id`，那是它该在
// 的地方——按用户真正会去那儿找的地方摆，不是在概览卡头上常驻一行。

const nodeText = computed(() => {
  const n = shownNode.value;
  if (!n) return '—';
  return n.ok ? [tildePath(n.path), n.version].filter(Boolean).join('  ') : '未检测到可用 Node（' + n.reason + '）';
});

// 指标格里只放短值，完整内容进 title。
// 2026-10-07：设计稿的 metrics 是三等分格，每格只有约 1/3 卡宽。原来竖列时
// 「/usr/local/bin/node v25.9.0」这种全路径 + 版本号塞进去会把这一格撑到换行，
// 而换行后的指标行高低不齐，比省略更难看。路径仍在 title 里，一个字都没丢。
const nodeShortText = computed(() => {
  const n = shownNode.value;
  if (!n) return '—';
  return n.ok ? n.version || '已就绪' : '未检测到';
});
// 数据目录那一格显示的是**应用数据根目录** `~/.dsh-xlink`（2026-10-08 用户
// 定的），不是当前实例目录 `~/.dsh-xlink/<family>/desktop/`。
//
// 理由是那一格只有约 141px 宽，而实例目录经 `display_short` 的 38 字截断后
// 变成 `~/.dsh-xlink/dsh/…` —— 尾巴上挂一个省略号，看起来像一条坏掉的路径，
// 而不是像一条路径。「这个应用的数据放在哪」的答案就是根目录那一层，而实例
// 层是更细的事实，挂在 title 上，一个字都没丢。
//
// `tildePath` 在这里几乎总是原样返回：Rust 已经把 home 折成了 `~`。留着它
// 是为了 `DSH_XLINK_HOME` 被指到 home 之下时仍能折叠。
const dataDirText = computed(() => {
  const dir = (kernel.value && kernel.value.xlink_home) || (isMcode.value ? mcodeView.value?.data_dir : '');
  return dir ? tildePath(dir) : '—';
});
// 指标格显示应用根目录，实体目录进 title；MiniMax 的实例目录来自它自己的状态，
// 与 DSH 的 `KernelStatus.data_dir` 同义。
const instanceDataDir = computed(
  () => (isMcode.value ? mcodeView.value?.data_dir : kernel.value && kernel.value.data_dir) || '—',
);

const urlText = computed(() => {
  if (isMcode.value) {
    return mcodeView.value?.running && mcodeView.value?.port
      ? 'http://127.0.0.1:' + mcodeView.value.port
      : '—';
  }
  return running.value ? 'http://127.0.0.1:' + kernel.value.port : '—';
});

// Node 环境结论（自动检测口径：是否满足 dsh 的 ^22.19 || >=24）。悬浮在
// 「当前内核」标题旁的 ℹ️ 上展示；不达标时的具体原因与「自动安装」入口在
// 本卡的 Node.js 行，这里只给一句结论。
const nodeRequirementText = computed(() => {
  const n = shownNode.value;
  if (!n) return '—';
  if (isMcode.value) {
    return n.ok
      ? 'node ' + n.version + '（MiniMax 工作台使用）'
      : '未检测到 MiniMax 工作台可用的 Node.js';
  }
  return n.ok
    ? 'Node.js ' + n.version + '（符合运行要求）'
    : '未检测到符合要求的 Node.js（需要 22.19 或 24 以上版本）';
});

// MiniMax 的错误与「旧记录挡住恢复」都在同一张卡里说清，不另开一张卡。
const mcodeIssue = computed(() =>
  isMcode.value
    ? mcode.cleanupError || mcode.error || mcodeView.value?.error || ''
    : '',
);

// 重新探测本机环境里的 Node（不读也不写 settings.node_path，探到什么都原样显示）。
// MiniMax 用壳托管的 Node：重探走它自己的缓存清理与状态重读（refreshMcodeNode），
// 不复用 DSH 的 detect_node —— 那条按壳设置里的 node_path 解析。
function onDetectNode() {
  if (isMcode.value) {
    refreshMcodeNode();
    return;
  }
  const info = detectNode();
  if (info) {
    info.then((result) => {
      if (result) detectedNode.value = result;
    });
  }
}

// 容错横幅：有被看护停用的插件，或上次启动事故未恢复时保持可见。
const quarantined = computed(() => (store.view && store.view.quarantined) || []);
const hasUnrecovered = computed(() => !!(store.lastIncident && !store.lastIncident.recovered));
const guardVisible = computed(() => quarantined.value.length > 0 || hasUnrecovered.value);
const guardText = computed(() => {
  if (quarantined.value.length > 0) {
    return (
      '以下插件导致工作台启动异常，已自动停用：' +
      quarantined.value.map((q) => q.name).join('、') +
      '。请查看原因后选择卸载或重新启用。'
    );
  }
  return (store.lastIncident && store.lastIncident.message) || '上次工作台启动失败。';
});

// 归因口径（cause → 标题 / 判断 / 下一步去哪个面板）收在 `incidents.js`：
// 它此前与 IncidentModal 各有一份，两边各漏过一次 `env`。
const guardDestination = computed(() =>
  incidentDestination(store.lastIncident, quarantined.value.length)
);
const guardDestinationLabel = computed(() => incidentDestinationLabel(guardDestination.value));
// 非致命前端异常不弹模态框（见 store.js 的 showIncident）：横幅是它唯一的入口，
// 因此这里必须显式要求打开面板，否则「查看详情」会变成空操作。
const guardTitle = computed(() => incidentBannerTitle(store.lastIncident));
const guardPriorCrash = computed(() => incidentPriorCrashText(store.lastIncident));
function openIncidentDetails() {
  showIncident(store.lastIncident, { force: true });
}

/**
 * 从启动失败横幅进启动诊断（设计 §2.5.1 的三个入口之一）。
 *
 * **只在这桩事故关联着某次启动记录时显示**：运行期事故（页面自检上报）没有
 * 对应记录，此时打开的是「最近一条启动」，那可能是另一次成功启动——事故
 * 面板旁边摆一条 `成功` 的时间线，用户只会更困惑（2026-10-18 实机截图）。
 */
const linkedRunId = computed(() => incidentRunId(store.lastIncident));
function openStartupRun() {
  const runId = linkedRunId.value;
  if (!runId) return;
  openStartupDiagnosis(runId, 'overview');
}
function goGuardDestination() {
  store.activePanel = guardDestination.value;
}

const toggleDisabled = computed(() => {
  if (store.starting) return true;
  if (running.value) return globalBusy.value;
  return !canStart.value || globalBusy.value;
});

function onToggle() {
  if (running.value) {
    stopWorkbench();
  } else {
    startWorkbench();
  }
}

const dshAction = computed(() =>
  running.value
    ? {
        icon: store.starting ? Loading : VideoPause,
        text: '停止',
        danger: true,
        primary: false,
        loading: store.starting,
        disabled: toggleDisabled.value,
        title: '停止 DeepSeek 工作台',
        onClick: onToggle,
      }
    : {
        icon: store.starting ? Loading : VideoPlay,
        text: store.starting ? '启动中' : '启动',
        danger: false,
        primary: true,
        loading: store.starting,
        disabled: toggleDisabled.value,
        title: canStart.value ? '启动 DeepSeek 工作台' : '尚未安装可用的 DeepSeek 内核',
        onClick: onToggle,
      },
);

const mcodeAction = computed(() => {
  if (!mcodeExperience.value) return null;
  if (mcodeView.value?.recovery_snapshot) {
    const loading = isLoading('discardMcodeRunRecord');
    return {
      icon: loading ? Loading : Delete,
      text: '清理',
      danger: true,
      primary: false,
      loading,
      disabled: mcodeBusy.value,
      title: '清理 MiniMax 残留运行记录（不会结束正在运行的进程）',
      onClick: discardMcodeRunRecord,
    };
  }
  if (mcodeView.value?.running) {
    const loading = isLoading('stopMcode');
    return {
      icon: loading ? Loading : VideoPause,
      text: loading ? '停止中' : '停止',
      danger: true,
      primary: false,
      loading,
      disabled: mcodeBusy.value,
      title: '停止 MiniMax 工作台（会中断正在执行的任务）',
      onClick: stopMcode,
    };
  }
  if (mcodeView.value?.stop_required) {
    const loading = isLoading('stopMcode');
    return {
      icon: loading ? Loading : VideoPause,
      text: '重试停止',
      danger: true,
      primary: false,
      loading,
      disabled: mcodeBusy.value,
      title: '重试停止 MiniMax 服务',
      onClick: stopMcode,
    };
  }
  return {
    icon: VideoPlay,
    text: '启动',
    danger: false,
    primary: true,
    loading: false,
    disabled: mcodeBusy.value || !mcodeView.value?.installed,
    title: mcodeView.value?.installed ? '启动 MiniMax 工作台' : '尚未安装 MiniMax 内核',
    onClick: startMcode,
  };
});

const familyActions = computed(() => ({ dsh: dshAction.value, mcode: mcodeAction.value }));

// 「选择并安装内核」跳到版本页并顺手拉取发布列表，
// 用户到达时 npm 版本列表已就位。
function goVersions() {
  store.activePanel = 'versions';
  // 装的是「内核版本」页要看的发布列表，按那一页自己的内核选择决定要不要拉。
  if (!mcodeExperience.value || pageFamilies.versions !== 'mcode') checkUpdates();
}

// 页头说明收进标题旁的 ⓘ（Kami 合同 §3.1：不常驻一整句 page-desc）。
const PAGE_DESC = '查看工作台运行状态、今日用量与系统健康。';
</script>

<template>
  <section class="panel">
    <!-- 页头：标题 + 一句话说明这一页回答什么问题。宽版下主区已经有足够
         横向空间，不必再靠卡片堆叠来暗示层次。 -->
    <div class="page-head">
      <div class="page-head__text"><PageHeadIcon :page="'overview'" />
        <h1 class="page-title">概览</h1>
        <el-tooltip placement="bottom-start" effect="dark" :content="PAGE_DESC">
          <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="PAGE_DESC"><InfoFilled /></el-icon>
        </el-tooltip>
      </div>
    </div>

    <!-- 页头下的动作排（Kami §8.1）：官网网页版是壳级动作（窗口由壳自己管，
         两个内核下都能开）；内核切换器只切下面第一行的「当前内核」卡与「系统健康」
         的读数——今日用量、最近操作、需要关注是两内核共用的公共 UI，不跟着变。 -->
    <div class="overview-actions">
      <el-button
        class="btn-action"
        :class="{ 'btn-chat': !officialChatOpen, 'btn-danger': officialChatOpen }"
        size="small"
        :icon="officialChatOpen ? CircleClose : ChatDotRound"
        :disabled="store.starting || globalBusy"
        :loading="isLoading('officialChat')"
        :title="officialChatOpen ? '关闭 DeepSeek 官网网页版' : '打开 DeepSeek 官网网页版'"
        @click="toggleOfficialChat"
      >
        官网网页版
      </el-button>
      <FamilySwitch :model-value="family" :statuses="familyStatuses" :actions="familyActions" @update:model-value="pickFamily" />
      <div v-if="!mcodeExperience" class="kernel-single-control">
        <span class="deepseek-wordmark">DeepSeek</span>
        <span class="kernel-single-control__status" :class="dshKernelStatus.cls">
          <span class="dot"></span>{{ dshKernelStatus.text }}
        </span>
        <button
          type="button"
          class="kernel-single-control__action"
          :class="{ 'is-danger': dshAction.danger, 'is-primary': dshAction.primary }"
          :disabled="dshAction.disabled || dshAction.loading"
          :aria-label="dshAction.title"
          :title="dshAction.title"
          @click="dshAction.onClick"
        >
          <el-icon class="kernel-single-control__action-icon" :class="{ 'is-loading': dshAction.loading }">
            <component :is="dshAction.icon" />
          </el-icon>
          <span>{{ dshAction.text }}</span>
        </button>
      </div>
    </div>

    <!-- 概览主栅格：设计稿的 `.grid`（1.25fr / 0.75fr），行序由各卡的
         `order` 决定，详见下面 `<ControlTower />` 那段注释。
         2026-11-07：不再按内核整页替换——MiniMax 与 DSH 共用这一份骨架、
         同一张「当前内核」卡与同一张今日用量卡，只是数据源与可用动作不同。 -->
    <div class="overview-grid">
      <!-- 首次运行引导：未安装任何内核时给出两条路径——去版本页挑选，
           或直接安装当前最新稳定版。横跨整行，因为它比下面任何一张卡都优先。
           MiniMax 的未安装状态就在「当前内核」卡里给安装入口，不铺这条引导。 -->
      <Transition name="panel">
        <div
          v-if="!isMcode && noKernel && !store.starting && !running"
          class="callout callout-firstrun"
          role="alert"
        >
          <div class="callout-icon" aria-hidden="true">
            <el-icon><Warning /></el-icon>
          </div>
          <div class="callout-body">
            <h3>欢迎使用 Dsh-Xlink</h3>
            <p>尚未安装工作台内核，请先安装一个版本后再启动。</p>
            <div class="btn-row">
              <el-button type="primary" :icon="Box" :disabled="globalBusy" @click="goVersions">
                选择并安装内核
              </el-button>
              <el-button :icon="Download" :loading="isLoading('firstRunLatest')" :disabled="globalBusy" @click="installLatestRelease">
                安装最新版本
              </el-button>
            </div>
          </div>
        </div>
      </Transition>

      <!-- 左列：当前内核。宽版下它是这一页最需要横向空间的一张卡——
           地址、路径与用量条并排放得下，不必再一条一条竖着列。
           2026-10-07 按设计稿重排：主操作（工作台 / 官网网页版）从卡底那排
           提到卡头（它们是这一页最高频的两个动作，紧贴标题才不用视线下移），
           读数从「一串 dt/dd 竖列」改成「大版本号 + 状态行 + 指标格」——
           竖列时每条读数独占一行，五行就把卡拉到和右栏一样高。 -->
        <div class="card kernel-card">
          <div class="card-head">
            <h2 class="kernel-title">
              <span class="card-title-icon" aria-hidden="true"><el-icon><Monitor /></el-icon></span>
              当前内核
              <el-tooltip placement="bottom-start" :show-after="80">
                <template #content>
                  <div class="card-info-tooltip">
                    <div>Node.js 环境</div>
                    <div>{{ nodeRequirementText }}</div>
                  </div>
                </template>
                <el-icon class="card-info-icon" tabindex="0" role="note" :aria-label="nodeRequirementText"><InfoFilled /></el-icon>
              </el-tooltip>
            </h2>
            <!-- 主操作在卡头右侧，与标题同一行（2026-10-07 用户要求：原先两个
                 按钮窝在标题下面那一行左侧，视线要往下再折一次才找到）。原先
                 占着这个位置的实例 caption「DSH / default-dev」已按同一要求
                 删除——多实例是实现细节，绝大多数用户只有一个实例。
                 2026-11-08：官网网页版已经提到页头当壳级按钮，这张卡里的动作
                 只剩会启停当前内核的那几个。 -->
            <div class="kernel-header-actions">
              <!-- 常规启停按钮已并入页头动作排的具体内核胶囊内；这里只留
                   MiniMax 非运行异常/未安装时的恢复与安装入口。 -->
              <template v-if="isMcode && !mcodeView?.running">
                <el-button
                  v-if="mcodeView?.recovery_snapshot"
                  class="btn-action"
                  size="small"
                  :icon="Delete"
                  :loading="isLoading('discardMcodeRunRecord')"
                  :disabled="mcodeBusy"
                  title="若已重启电脑且旧服务已停止，点此清理残留状态（不会结束正在运行的进程）"
                  @click="discardMcodeRunRecord"
                >
                  清理残留记录
                </el-button>
                <el-button
                  v-else-if="mcodeView?.stop_required"
                  class="btn-action btn-danger"
                  size="small"
                  :icon="VideoPause"
                  :loading="isLoading('stopMcode')"
                  :disabled="mcodeBusy"
                  title="重试停止 MiniMax 服务"
                  @click="stopMcode"
                >
                  重试停止
                </el-button>
                <el-button
                  v-if="mcodeView && !mcodeView.installed"
                  class="btn-action"
                  size="small"
                  :icon="Download"
                  :disabled="mcodeBusy"
                  @click="goVersions"
                >
                  安装内核
                </el-button>
              </template>
            </div>
          </div>

          <div class="kernel-summary">
            <!-- 版本号、状态行与次级入口同属一个竖向块（设计稿 `.kernel-summary`
                 里那层 div）。2026-10-08 用户要求「操作按钮迁移到版本号右侧，
                 靠右显示」，此前那一排三枚次级入口（工作台窗口 / 刷新工作台 /
                 官网网页版窗口）在指标格**下方**独占一行，读数与动作被一段
                 竖线分开，视线要往下再折一次。

                 为什么这一块内部还是竖排、且状态行要单独占第二行：横排时状态
                 胶囊会随内核状态换行到不同位置，读法不稳定（这条 2026-10-07
                 就定过，本轮只是把第三个元素接进来，理由没变）。而实测宽度
                 （用户 1040px 宽窗截图）显示三样东西**不能挤在一行**：版本号
                 `0.2.1-alpha.1` 占 98px，三枚按钮含间隙占 354px，状态行
                 （状态胶囊 + 工作台地址 + 查看状态）占 287px，三者合计 739px，
                 远超卡内可用宽 482px——真挤在一行，状态行只剩约 110px，会折成
                 三四行。所以落位是**版本号 + 按钮同一行（右对齐）、状态行
                 独占第二行**，不是三者平铺。 -->
            <div class="kernel-summary-main">
              <!-- 纯文字，不再是「tag 图标 + 药丸」的徽标（2026-10-08 用户
                   截图要求：移除 tag icon、放大、靠最左）。设计稿的
                   `.kernel-version` 就是一段纯文字——18px / 700 / 主文字色，
                   没有边框、没有底、没有前置图形。此前的 VersionBadge 把
                   它关进一个 22px 的胶囊里：图形段与左右各 5/8px 内边距把
                   首字推离左缘，13px 的灰字（`--text-secondary`）也让这条
                   「我现在跑的是哪个内核」读起来像一行脚注。这里放大到
                   20px 并用主文字色，它才是这一卡真正的主读数。 -->
              <div
                class="kernel-version"
                :title="'当前内核版本：' + kernelVersionText"
              >
                {{ kernelVersionText }}
              </div>
              <!-- 次级入口：仅在对应服务开启后出现，作为窗口层的入口，视觉上压低
                   权重（ghost 风格），与卡头的主按钮做明显区分。
                   这一排现在只剩两枚，而且**都是「把窗口带到台前」**：都不改变内核
                   状态，所以按 AGENTS.md 的 IA 规则同属次级入口这一排，不许往主按钮
                   旁边堆会启停内核的动作。

                   2026-10-15 用户要求隐藏「刷新工作台」，它此前是这一排里唯一的
                   **动作**（换掉整个工作台窗口，见 harness_cmd）。**入口隐藏不等于
                   能力删除**：`store.js` 的 `forceReloadHarnessWindow` 与 Rust 的
                   `harness_force_reload` / `reset_budget` 全部原样留着，等的是把这条
                   一键出路挪到事故面板 / 控制塔（那里本来就在讲黑屏与自愈），或者
                   由维护者另行决定删掉。判据见 ui/test/designAlignment.test.js
                   「概览页不显示「刷新工作台」，一键重建那条能力不许跟着删」——
                   **别把它当死代码顺手清掉**：手动出路只能变成两步（关掉工作台窗口，
                   再点「工作台窗口」重新打开，走完整建窗路径，同样换掉渲染进程），
                   并不等于没有。

                   2026-10-08 从指标格下方搬到版本号这一行的右侧（靠右对齐）。
                   「查看日志」不在这一排（早于本轮就已移除）：它与下面「系统健康 →
                   日志系统」是同一件事的两个入口，而两者做的事还不一样——那个按钮
                   直接开独立全屏窗口（跳过列表），那一行走日志弹层。同一屏上两个
                   日志入口、点开结果还不一致，用户没法建立预期。
                   **独立日志窗口的能力因此没有丢失，反而回到了它该在的地方**：现在
                   「系统健康」那一格自己就开独立窗口，弹层里的「全屏」按钮是第二条
                   通路（`logs.js::openLogWindow`，两个入口共用这一份实现）。
                   设计说明 §4 要求的「保留刷新、折叠侧栏和独立日志窗口入口」三项都在
                   弹层里。 -->
              <Transition name="subrow">
                <!-- 工作台窗口按内核各一枚（DSH 的 harness / MiniMax 的 mcode-workbench），
                     官网网页版窗口是壳级窗口，两个内核下都要能从这一页唤起（页头那枚
                     只负责开 / 关）。2026-11-09 用户要求：MiniMax 页签下也要有和 DSH
                     一样的这排快捷按钮。 -->
                <div v-if="workbenchRunning || officialChatOpen" class="btn-row btn-row-sub">
                  <el-button
                    v-if="!isMcode && running"
                    class="btn-sub"
                    size="small"
                    :icon="TopRight"
                    :loading="isLoading('openHarness')"
                    :disabled="globalBusy"
                    title="在「会话」页中打开工作台"
                    @click="openHarnessWindow"
                  >
                    进入工作台
                  </el-button>
                  <el-button
                    v-if="isMcode && mcodeView?.running"
                    class="btn-sub"
                    size="small"
                    :icon="TopRight"
                    :loading="isLoading('openMcode')"
                    :disabled="mcodeBusy"
                    :title="mcodeView.window_open ? '切换到 MiniMax 工作台' : '打开 MiniMax 工作台'"
                    @click="openMcode"
                  >
                    进入工作台
                  </el-button>
                  <el-button
                    v-if="officialChatOpen"
                    class="btn-sub"
                    size="small"
                    :icon="TopRight"
                    :loading="isLoading('openOfficialChatWindow')"
                    :disabled="globalBusy"
                    title="切换到 DeepSeek 官网网页版"
                    @click="openOfficialChatWindow"
                  >
                    切到官网网页版
                  </el-button>
                </div>
              </Transition>
              <div class="kernel-status-row">
                <span class="status-pill">
                  <span class="dot" :class="kernelStatus.cls"></span>
                  <span>{{ kernelStatus.text }}</span>
                </span>
                <span class="kernel-detail">工作台地址 {{ urlText }}</span>
                <!-- 「查看状态」进内核状态诊断：版本 / 运行 / 端口 / 数据目录的
                     一张读数表。它不探测，只解释用户眼前这份快照。 -->
                <el-button
                  class="kernel-status-link"
                  text
                  size="small"
                  @click="openKernelStatusDiagnosis(store.activePanel, isMcode ? 'mcode' : 'dsh')"
                >
                  查看状态
                </el-button>
              </div>
            </div>
          </div>

          <div class="metrics">
            <div class="metric">
              <div class="metric-label metric-label-with-action">
                <span>Node.js</span>
                <span class="metric-actions">
                  <el-button
                    v-if="!isMcode && shownNode && !shownNode.ok"
                    size="small"
                    text
                    :loading="isLoading('installNode')"
                    :disabled="globalBusy"
                    title="联网自动下载并安装 Node.js"
                    @click="onInstallNode"
                  >
                    自动安装
                  </el-button>
                  <el-button
                    size="small"
                    text
                    :icon="Monitor"
                    :loading="isLoading('detectNode')"
                    :disabled="globalBusy"
                    title="重新检测本机已安装的 Node.js"
                    @click="onDetectNode"
                  >
                    重新检测
                  </el-button>
                </span>
              </div>
              <div class="metric-value" :title="nodeText">{{ nodeShortText }}</div>
            </div>
            <div class="metric">
              <div class="metric-label metric-label-with-action">
                <span>数据目录</span>
                <el-button
                  size="small"
                  text
                  :icon="FolderOpened"
                  :loading="isLoading('openDataDir')"
                  title="打开数据文件夹"
                  @click="openDataDir"
                >
                  打开
                </el-button>
              </div>
              <!-- title 挂实例目录：格子里显示根，悬浮给的是「当前这一份
                   实例实际在哪儿」。两者都要有——只给一个，用户就只能二选一。 -->
              <div
                class="metric-value metric-value--path"
                :title="'数据目录：' + dataDirText + '\n当前工作区：' + instanceDataDir"
              >
                {{ dataDirText }}
              </div>
            </div>
          </div>

          <!-- MiniMax 的错误与「旧记录挡住恢复」都在同一张卡里说清，不另开卡。 -->
          <el-alert
            v-if="mcodeIssue"
            class="mcode-overview-issue"
            type="error"
            :closable="false"
            show-icon
            :title="mcodeIssue"
          />

      <!-- 更新提示与它的动作**同行**（2026-10-08 用户要求「按钮和更新信息一行显示」）。
           此前 `el-alert` 与装按钮的 `.btn-row` 是两个兄弟节点：alert 占满一整行，
           按钮掉到下一行，卡片因此凭空高一块，而两块之间没有任何语义关联。 -->
      <div v-if="store.shellUpdateVersion" class="update-banner">
        <el-alert :title="store.shellUpdateText" type="warning" :closable="false" show-icon />
        <el-button
          class="btn-action"
          type="warning"
          :icon="Refresh"
          :loading="isLoading('installShellUpdate')"
          :disabled="globalBusy"
          @click="installShellUpdate"
        >
          更新并重启
        </el-button>
      </div>

      <div v-if="!isMcode && guardVisible" class="callout" role="alert">
        <div class="callout-icon" aria-hidden="true">
          <el-icon><Warning /></el-icon>
        </div>
        <div class="callout-body">
          <h3>{{ guardTitle }}</h3>
          <p>{{ guardText }}</p>
          <p v-if="guardPriorCrash" class="muted">上一次内核意外退出：{{ guardPriorCrash }}</p>
          <div class="btn-row">
            <el-button size="small" type="warning" plain :icon="View" @click="openIncidentDetails">
              查看详情
            </el-button>
            <!-- 事故面板给的是「处置」——被停用了哪些插件、下一步做什么；
                 启动诊断给的是「过程」——停在哪一步、每个阶段耗时多少。
                 两者职责不同，不能用一个顶掉另一个（设计 §2.5.1 入口表）。 -->
            <el-button v-if="linkedRunId" size="small" text :icon="Tickets" @click="openStartupRun">
              查看启动诊断
            </el-button>
            <el-button size="small" text :icon="Connection" @click="goGuardDestination">
              {{ guardDestinationLabel }}
            </el-button>
          </div>
        </div>
      </div>

      <!-- 这里只留「更新并重启」：它条件出现（查到新版本才有），塞进卡头会
           平时占位、偶尔把标题挤掉。按钮只写名词不写「打开/关闭」：动作方向
           由 icon 表达——工作台 ▶ 启动（VideoPlay）/ ⏸ 停止（VideoPause）。

           「查看日志」原先也在这一排（2026-10-07 迁走）：它与「系统健康 → 日志系统」
           是同一件事的两个入口，而两者做的事还不一样——按钮直接开独立全屏窗口
           （跳过列表），那一行走日志弹层。同一屏上两个日志入口、点开结果还
           不一致，用户没法建立预期。原先那条捷径已随之删除。现在全应用的日志
           入口统一走弹层（事故 / 预检 / 诊断页本来也都是同一个），要更大屏就在
           弹层里点「全屏」。 -->
      <p v-if="!isMcode && !store.starting && !running && !canStart" class="muted" style="margin: 0">
        尚未安装可用内核，请先到「内核版本」页安装。
      </p>
    </div>

      <!-- 今日模型用量（2026-10-31 用户要求）：概览中间一行整宽卡片。
           原先「今日用量」是「当前内核」卡里的第三格指标，和 Node.js / 数据目录
           挤在同一排——它回答的是「今天用了什么模型」，属于使用量而不是内核状态。
           移出来之后当前内核只剩 Node.js + 数据目录两格；这里同时给今日总量与
           Top 3（后端 `today_models`，与 today_tokens 同一次命中）。
           2026-11-08：这张卡是两内核共用的公共 UI，不跟着页头的内核切换变。 -->
      <div class="card usage-today-card">
        <div class="card-head">
          <h2 class="usage-today-title">
            <span class="card-title-icon" aria-hidden="true"><el-icon><TrendCharts /></el-icon></span>
            今日模型用量
            <el-tooltip placement="bottom-start" :show-after="80">
              <template #content>
                <div class="card-info-tooltip">{{ usageDayTip }}</div>
              </template>
              <el-icon class="card-info-icon" tabindex="0" role="note" :aria-label="usageDayTip"><InfoFilled /></el-icon>
            </el-tooltip>
          </h2>
          <span class="usage-today-total" :title="usageDayTip">
            <strong class="usage-today-value">{{ usageDayText }}</strong>
            <span class="usage-today-requests">{{ usageTodayRequestsText }}</span>
            <el-button text size="small" type="primary" @click="store.activePanel = 'usage'">查看详情</el-button>
          </span>
        </div>
        <ol v-if="todayRows.length" class="usage-top-list">
          <li v-for="(model, index) in todayRows" :key="model.key" class="usage-top-row">
            <span
              class="usage-rank"
              role="img"
              :aria-label="TOP_RANKS[index].label"
              :style="{ color: TOP_RANKS[index].color }"
            >
              <el-icon :size="22" aria-hidden="true"><Trophy /></el-icon>
              <span class="usage-rank__num" aria-hidden="true">{{ index + 1 }}</span>
            </span>
            <span class="usage-model-name" :title="model.key">{{ model.model }}</span>
            <span class="usage-model-bar" aria-hidden="true">
              <span
                class="usage-model-bar-fill"
                :style="{ width: model.sharePercent + '%', background: model.color }"
              ></span>
            </span>
            <span class="usage-model-tokens">{{ model.tokensText }}</span>
            <span class="usage-model-share">{{ model.shareText }}</span>
          </li>
        </ol>
        <p v-else class="usage-today-empty muted">
          {{ usage.data ? '今天还没有模型用量记录。' : '正在统计今日用量…' }}
        </p>
      </div>

      <!-- 2026-10-07 按设计稿改骨架。原先是「左右两列各自竖着堆」：左列只有
           当前内核，右列堆控制塔三张卡 + 套餐用量，右列因此比左列长出一大截，
           而左列下方空着半屏。设计稿的排布是按**行**走的：

             第 1 行  当前内核（1.25fr） | 系统健康（0.75fr）
             第 2 行  今日模型用量（整宽）
             第 3 行  需要关注 | 最近操作（左右并排）

           2026-10-28：原第 2 行整宽的「套餐用量」卡按用户要求迁到侧栏
           「用量分析」页。
           2026-10-31：用户要求把「今日用量」从当前内核卡移出，在中间插一张
           整宽的「今日模型用量」卡（今日总量 + Top 3）。

           「需要关注」移到末行是 2026-10-07 用户改的：异常清单是**要处理**的
           东西，不该占住首行把「当前内核」挤到第二眼。

           实现方式：`<ControlTower />` 是 Vue 3 fragment（需要关注 / 系统健康 /
           最近操作三张卡是它的三个并列根节点），放进这个 grid 后三张卡直接成为
           栅格子项，**不需要拆成三个组件、也不会触发三次数据拉取**。
           但它们的 DOM 顺序是「三张塔卡在前、内核卡在后」，与视觉顺序不一致，
           所以每张卡显式给 `order` + `grid-column`：栅格按 order 排序后自动排布，
           某张卡缺席时其余各归其位（`order` 方案对「需要关注」不存在的情况
           免疫，写死 grid-row 就不会）。 -->
      <!-- 控制塔常驻，三张卡的作用域不同：
           · 系统健康跟着页头的内核切换读（前两行换成 MiniMax 的插件 / 技能读数，
             日志与快照是壳自己的账，两个内核同一份）；
           · 最近操作是壳的诊断运行记录，两个内核共用；
           · 需要关注只收 DSH 的事故 / Node / 预检 / 设置告警，MiniMax 这一路还没有
             对应数据源，先不拿 DSH 的读数冒充。 -->
      <ControlTower
        :is-mcode="isMcode"
        @open-incident="openIncidentDetails"
        @go-panel="(name) => (store.activePanel = name)"
      />

    </div>
  </section>
</template>

<style scoped>
/* 概览这一个面板的 `.panel` 要占满 `main` 的内容高度，末行才有「剩余空间」
   可吃。`main` 是 `flex: 1` 的 flex item、高度确定，所以这里的 `100%` 解得开；
   换成 `height: auto` 的普通块就解不开——百分比高度落在高度为 auto 的祖先上会
   当成 auto，整条规则静默失效。 */
.panel {
  min-height: 100%;
  container-type: inline-size;
}
/* 页头下的动作排（Kami §8.1）：收进纸墨控制条，与下方卡片网格同源。 */
.overview-actions {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 10px 12px;
  min-height: 34px;
  padding: 7px 14px;
  background: var(--surface-raised);
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-card);
}
.kernel-single-control {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 3px 4px 3px 10px;
  border: 1px solid var(--border);
  border-radius: var(--radius-card);
  background: var(--surface-sunken);
  font-size: var(--fs-5);
}
.kernel-single-control__status {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  color: var(--text-muted);
  font-size: var(--fs-3);
}
.kernel-single-control__status .dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--text-muted);
}
.kernel-single-control__status.ok .dot { background: var(--success); }
.kernel-single-control__status.bad .dot { background: var(--danger); }
.kernel-single-control__action {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  height: 22px;
  padding: 0 8px;
  border: 1px solid var(--border);
  border-radius: calc(var(--radius-control) - 1px);
  background: var(--surface-raised);
  color: var(--text-secondary);
  font-size: var(--fs-3);
  font-weight: 600;
  line-height: 1;
  white-space: nowrap;
  cursor: pointer;
  transition: background-color 140ms ease, border-color 140ms ease, color 140ms ease;
}
.kernel-single-control__action.is-primary {
  border-color: var(--accent-line);
  color: var(--accent-strong);
}
.kernel-single-control__action.is-primary:enabled:hover {
  border-color: var(--primary-bg);
  background: var(--primary-bg);
  color: var(--primary-text);
}
.kernel-single-control__action.is-primary:enabled:active {
  border-color: var(--primary-bg-active);
  background: var(--primary-bg-active);
  color: var(--primary-text);
}
.kernel-single-control__action.is-danger {
  border-color: var(--danger-line);
  color: var(--danger);
}
.kernel-single-control__action.is-danger:enabled:hover {
  border-color: var(--danger);
  background: var(--danger-fill);
  color: var(--danger-strong);
}
.kernel-single-control__action:focus-visible {
  outline: 2px solid var(--focus-ring);
  outline-offset: 1px;
}
.kernel-single-control__action:disabled {
  opacity: 0.48;
  cursor: not-allowed;
}
.kernel-single-control__action-icon { font-size: var(--fs-4); }
/* 信息行文本行高居中：胶囊 / 按钮与文本垂直对齐（grid 行默认顶对齐）。 */
.kv dt,
.kv dd {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
}
/* 信息行的纵向行距大头不在 gap，在行盒本身。带操作按钮的三行（Node.js /
   数据目录 / 今日用量）被 Element 的 small 按钮 24px 外框顶高，而按钮文字
   只有 12px——上下各 6px 是纯空气。裸文本行按 13px × 1.5 只有 19.5px，
   于是同一张卡里五行行高参差约 4px，gap 再怎么调也只是在错高上补空气。
   收到 20px 后五行统一等于文本行盒，gap 才真的成了唯一的行距来源。
   横向 padding 保持 Element 默认的 11px 不动：这些是无底色 text 按钮，
   padding 看不见、只负责可点面积，砍它等于悄悄缩小热区。 */
.kv {
  row-gap: 4px;
}
.kv .el-button {
  height: 20px;
}
/* 信息行里的状态胶囊比品牌区小一号；并抵消窄窗媒体查询的
   `.status-pill { margin-left: auto }`——那条规则是为品牌行右推准备的，
   在信息行里会把胶囊推到整行最右（与下方文本列错位）。 */
.kv .status-pill {
  margin-left: 0;
  padding: 1px 8px;
  gap: 4px;
  font-size: var(--fs-5);
}
.kv .status-pill .dot {
  width: 6px;
  height: 6px;
}
/* 「当前内核」标题行：标题 + ℹ️ + 主操作按钮在左，实例 caption 在最右。 */
.kernel-title {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0;
}
/* 卡头里的主操作：与标题同排，撑开可点区域之外不额外占位。盒高 / 内边距 /
   字号 / 图标槽**不在这里**——它们按角色而不是按页面划分，已收进 theme.css 的
   `.card-head .el-button`，六个面板共用一份（理由见那里的注释：写在概览里就只有
   概览是这一档，而改之前同一屏里已经有两种大小的卡头按钮）。 */
.kernel-header-actions {
  display: flex;
  align-items: center;
  gap: 6px;
}

/* 更新提示与它的动作同行（2026-10-08 用户要求「按钮和更新信息一行显示」）。 */
.update-banner {
  display: flex;
  align-items: center;
  gap: 10px;
}
/* alert 吃掉余下宽度、按钮不换行：提示文字变长时先压缩提示而不是把按钮挤下去。 */
.update-banner :deep(.el-alert) {
  flex: 1;
  min-width: 0;
}

/* 概览主栅格。比例取设计稿 `.grid` 的 1.25fr / 0.75fr：左边的当前内核要放
   大版本号 + 状态行 + 两格指标（今日用量已搬到中间那张卡），右边的系统健康只有「名称 / 读数」两段，
   1:1 会把左边挤到换行。右列的 280px 下限保证「技能注册 + 读取失败 +
   点击重试」放得下（2026-10-07 由两列改单列就是为了这个，见 diagnostics.css）。 */
.overview-grid {
  display: grid;
  grid-template-columns: minmax(0, 1.25fr) minmax(280px, 0.75fr);
  /* 第 1 行按内容高，**末行吃掉剩余纵向空间**（2026-10-08 用户要求「两个功能块
     都增加高度，用满纵向高度」）。
     原来是 `align-content: start` + 不写行高：末行两张卡有多高就多高，于是
     内容少的时候下半屏空一大片。
     用 `minmax(min-content, 1fr)` 而不是 `minmax(0, 1fr)`：后者会在空间不够时
     把末行压扁，卡片内容溢出自己的格子（看着像布局坏了）；`min-content` 让
     末行至少装得下自己的内容，装不下就交给 `main` 的 `overflow-y: auto` 去滚，
     这是本仓的既定纪律——内容纵向滚动，横向溢出才是 bug。
     2026-10-31：「今日模型用量」作为整宽第二行插进内核+健康与末行之间，
     行模板恢复三行：auto（内核/健康）/ auto（今日用量）/ 末行吃剩余空间。 */
  grid-template-rows: auto auto minmax(min-content, 1fr);
  /* 账页语言：行与行之间不留缝（卡片自带上下 14px 内边距 + 账页线），列间
     留 24px（Kami §3 双列缝；旧 34px 是卡片时代的呼吸位）。 */
  gap: 12px 14px;
  align-content: start;
  /* `min-height: 100%` 的百分比要解到 `.panel` 上，所以那一层也必须是确定高度
     （见下面 `.panel` 那条）。栅格是 `.panel` 的 flex 子项，`flex: 1` 让它去
     领剩余空间，而不是靠 `min-height` 把 `.panel` 顶高。 */
  flex: 1;
  min-height: 0;
}
.overview-grid > .card,
.overview-grid > :deep(.diag-card--tower) {
  background: var(--surface-raised);
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-card);
  box-shadow: 0 1px 2px var(--overlay-faint);
  padding: 12px 16px;
  transition: border-color 160ms ease, box-shadow 160ms ease;
}
.overview-grid > .card:hover,
.overview-grid > :deep(.diag-card--tower:hover) {
  border-color: var(--border);
  box-shadow: 0 2px 8px var(--overlay-faint);
}
.overview-grid > :deep(.diag-card--attention) {
  border-color: var(--warning-line);
  box-shadow: inset 3px 0 0 var(--warning), 0 1px 2px var(--overlay-faint);
}
.overview-grid :deep(.diag-card__aside--ok),
.overview-grid :deep(.diag-card__aside--bad) {
  padding: 1px 9px;
  border-radius: 999px;
  font-size: var(--fs-3);
  font-weight: 500;
}
.overview-grid :deep(.diag-card__aside--ok) {
  background: var(--success-fill);
  color: var(--success);
}
.overview-grid :deep(.diag-card__aside--bad) {
  background: var(--danger-fill);
  color: var(--el-color-danger);
}
.overview-grid :deep(.diag-row) {
  padding-inline: 6px;
  border-radius: var(--radius-control);
  transition: background-color 140ms ease;
}
.overview-grid :deep(.diag-row:hover:not(.diag-row--static)) {
  background: var(--overlay-faint);
}
.overview-grid :deep(.diag-row__value) {
  font-variant-numeric: tabular-nums;
}
.overview-grid :deep(.run-tabs) {
  padding: 2px 8px;
  border-radius: 999px;
  background: var(--overlay-faint);
  border: 1px solid var(--border-soft);
  gap: 8px;
}
.overview-grid :deep(.run-tab--active::after) {
  bottom: -3px;
}
/* 首启时栅格里多一行引导条（`.callout-firstrun`，order 0），实际是四行内容：
   不补这一条的话 `1fr` 会落在「当前内核 / 系统健康」那一行，把一张几乎空的
   卡拉伸开，末行反而不吃剩余高度（2026-10-28 评审）。正常态仍是三行。 */
.overview-grid:has(.callout-firstrun) {
  grid-template-rows: auto auto auto minmax(min-content, 1fr);
}
/* 行序。栅格按 `order` 而非 DOM 顺序排布——`<ControlTower />` 是 fragment，
   它的三张卡在 DOM 里连在一起，与视觉顺序不同。写成 `order` 而不是
   `grid-row` 是因为「需要关注」缺席时行号会整体前移，order 对此免疫。
   末行是「需要关注 | 最近操作」左右并排（2026-10-07 用户定的落位，两张卡的
   order / grid-column 在 diagnostics.css 里）。
   套餐用量卡（原 order:3 整宽跨两列）已随用户要求迁出概览，落位规则一并删除。 */
.kernel-card { order: 1; grid-column: 1; }
/* MiniMax 的状态错误与更新提示同属卡内提示，与指标行隔开一点。 */
.mcode-overview-issue { margin-top: 10px; }
.mcode-overview-issue :deep(.el-alert__title) {
  white-space: pre-line;
  overflow-wrap: anywhere;
}
/* 今日模型用量：内核+健康之后、最近操作/需要关注之前的整宽一行。 */
.usage-today-card { order: 3; grid-column: 1 / -1; }
/* 首次运行引导比下面任何一张卡都优先，占第一行整宽。 */
.callout-firstrun { order: 0; grid-column: 1 / -1; }

/* 今日模型用量卡：卡头右侧是今日总量 + 请求次数；正文是 Top 3 列表，
   每行「序号 / 模型名 / 占比条 / tokens / 占比」。长度与高度都按整宽设计，
   三行合计约 90px，落在内核+健康与末行之间不抢纵向空间。 */
.usage-today-title {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0;
}
.usage-today-total {
  display: inline-flex;
  align-items: center;
  gap: 10px;
}
.usage-today-value {
  color: var(--text);
  font-size: var(--fs-9);
  font-weight: 700;
  letter-spacing: -0.01em;
  font-variant-numeric: tabular-nums;
}
.usage-today-requests {
  padding: 1px 8px;
  border-radius: 999px;
  background: var(--overlay-faint);
  border: 1px solid var(--border-soft);
  color: var(--text-secondary);
  font-size: var(--fs-3);
  font-variant-numeric: tabular-nums;
}
.usage-top-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
  margin: 0;
  padding: 2px 0;
  list-style: none;
}
.usage-top-row {
  display: grid;
  grid-template-columns: 24px minmax(0, 240px) minmax(0, 1fr) 64px 48px;
  align-items: center;
  gap: 8px;
  min-height: 24px;
  padding: 3px 6px;
  border-radius: var(--radius-control);
  font-size: var(--fs-5);
  transition: background-color 140ms ease;
}
.usage-top-row:hover {
  background: var(--overlay-faint);
}
.usage-rank {
  position: relative;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
}
.usage-rank__num {
  position: absolute;
  top: 38%;
  left: 50%;
  transform: translate(-50%, -50%);
  color: inherit;
  font-size: var(--fs-2);
  font-weight: 700;
  line-height: 1;
  font-variant-numeric: tabular-nums;
  pointer-events: none;
  user-select: none;
}
.usage-model-name {
  overflow: hidden;
  color: var(--text-secondary);
  font-family: ui-monospace, monospace;
  font-size: var(--fs-5);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.usage-model-bar {
  overflow: hidden;
  height: 6px;
  border-radius: 999px;
  background: var(--overlay-soft);
}
.usage-model-bar-fill {
  display: block;
  height: 100%;
  border-radius: 999px;
  transition: width 280ms cubic-bezier(.2, .8, .2, 1);
}
@media (prefers-reduced-motion: reduce) {
  .kernel-single-control__action,
  .usage-top-row,
  .usage-model-bar-fill,
  .overview-grid > .card,
  .overview-grid > :deep(.diag-card--tower),
  .overview-grid :deep(.diag-row) {
    transition: none;
  }
}
.usage-model-tokens {
  color: var(--text);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  text-align: right;
}
.usage-model-share {
  color: var(--text-muted);
  font-size: var(--fs-5);
  font-variant-numeric: tabular-nums;
  text-align: right;
}
.usage-today-empty {
  margin: 0;
  padding: 2px 0 4px;
  font-size: var(--fs-5);
}

/* 大版本号 + 状态行 + 次级入口落位。版本号是这一页字号最大的一处读数：它回答「我现在跑的是
   哪个内核」，而这条信息此前只是标题行右侧一个小徽标。
   `padding: 13px 0 12px` 取设计稿 `.kernel-summary` / `.kernel-version`。
   版本号与状态行在稿子里是**同一个竖向块**（版本号一行、状态行下一行），
   此前这里把它们横排并允许换行，于是状态胶囊有时贴到版本号右侧、有时掉到下一行，
   每种内核状态下这一行的读法都不一样。

   2026-10-08：第三样东西（次级入口那一排三枚按钮）也接进这个块。落位是
   **两行网格**而不是 flex 兄弟项 —— 理由是实测宽度，注释见模板里那段：
   版本号 84px + 按钮 347px + 状态行 287px = 718px > 卡内可用宽 482px，
   三者平铺必然把状态行挤到折行。所以：版本号与按钮同占第一行（按钮靠右），
   状态行 `grid-column: 1 / -1` 独占第二行、拿回整幅宽度。

   用网格而不是 `.kernel-summary` 的 flex + `margin-left: auto`：flex 里
   状态行与按钮仍是同一层的兄弟项，`flex-wrap` 会在宽度不够时把状态行挤到
   折行，而 `margin-left: auto` 那条靠右只能作用在「整块不换行」的前提上。 */
.kernel-summary {
  padding: 13px 0 12px;
}
.kernel-summary-main {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  column-gap: 16px;
  min-width: 0;
}
/* 版本号是一段**纯文字**主读数，不再是徽标。设计稿 `.kernel-version` 给的是
   18px / 700 / `letter-spacing: -0.02em` / 主文字色，没有边框也没有底；本处放大到
   20px（用户 2026-10-08 明确要求「文字放大」，稿子的 18px 在这一格里并不突出）。
   `margin-left: 0` 是「靠最左边」的落点——它此前挂在 VersionBadge 的图形段右侧，
   靠胶囊自己的 5px 内边距离左缘，去掉徽标后必须显式归零，否则会继承外层缩进。
   版本号不允许折行：它是一段无空格的版本串，wrap 会在点号处断开成
   「0.2.1-」/「alpha.1」两行，比占宽更难读。 */
.kernel-version {
  grid-column: 1;
  grid-row: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  margin-left: 0;
  color: var(--text);
  font-size: var(--fs-10);
  font-weight: 700;
  letter-spacing: -0.02em;
  font-variant-numeric: tabular-nums;
}
/* 次级入口：版本号右侧、靠右对齐。`justify-self: end` 是「靠右」的落点——
   网格项默认 `stretch`，不钉住的话这一格会被拉满整列，按钮贴着版本号而不是右边。
   三枚按钮合计约 347px（收小前 379px），版本号「0.4.1-rc.1」约 84px，间隙 16px，
   卡内可用宽 482px（实测）→ 余量约 36px。收小前只剩约 3px：三枚按钮几乎贴着版本号，
   版本串再长一点（`0.4.10-beta.2` 一类）就直接压上或折行，用户报的「都显示后会有点挤」
   就是这 3px。**版本号那格是 `minmax(0,1fr)`，它会把余量吃掉**——所以量余量必须量版本号
   的**文字**宽度（Range），拿格子宽度算出来的 need 恒等于可用宽，余量永远显示 0。 */
.kernel-summary-main .btn-row-sub {
  grid-column: 2;
  grid-row: 1;
  justify-self: end;
}
.kernel-status-row {
  grid-column: 1 / -1;
  grid-row: 2;
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px 10px;
  margin-top: 8px;
  min-width: 0;
}
.kernel-status-row .status-pill {
  padding: 2px 9px;
  border-radius: 999px;
  border: 1px solid var(--border-soft);
  background: var(--surface);
  font-size: var(--fs-3);
  font-weight: 500;
}
.kernel-detail {
  padding: 2px 8px;
  border-radius: var(--radius-control);
  background: var(--overlay-faint);
  color: var(--text-secondary);
  font-family: var(--font-mono);
  font-size: var(--fs-3);
  font-variant-numeric: tabular-nums;
}
.kernel-status-row .kernel-status-link {
  margin-left: 0;
  padding: 0;
  height: auto;
}

/* 这一屏的分割线走 theme.css 的全局刻蚀线标准（.card-head 的底线已在全局
   换成「2px / 两端收细 / --divider-strong」，这张卡不再需要 scoped 覆写）。
   这里只剩概览私有的两处：两格指标的上边线，以及格与格之间的竖线。
   竖线横过来，六边形跟着转 90°（左右收到 0、上下张开），且**收细比横线短**
   （22% vs 20%）：这一格只有几十像素高，按横线那 20% 去收，两端各削掉十几
   像素，出来是一片叶子而不是一道线——那正是中途返工过一次的地方。
   完整的 rationale（为什么不能用渐变、为什么否掉「一深一浅两条」的刻蚀槽）
   见 theme.css 刻蚀线那段与 ui/AGENTS.md 的设计标准，不在这里重复。 */
.metrics {
  position: relative;
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px;
  padding-top: 14px;
  border-top: 0;
}
.metrics::before {
  content: '';
  position: absolute;
  left: 0;
  right: 0;
  top: 0;
  height: 2px;
  background: var(--divider-strong);
  pointer-events: none;
  clip-path: polygon(0 50%, 20% 0, 80% 0, 100% 50%, 80% 100%, 20% 100%);
}
.metric { position: relative; min-width: 0; }
.metric + .metric {
  padding-left: 15px;
}
/* 竖线横过来：六边形跟着转 90°（左右收到 0、上下张开）。
   **收细比横线短**：这一格只有几十像素高，按横线那 20% 去收，两端各削掉十几
   像素，出来是一片叶子而不是一道线——那正是中途返工过一次的地方。 */
.metric + .metric::before {
  content: '';
  position: absolute;
  top: 0;
  bottom: 0;
  left: 7px;
  width: 2px;
  background: var(--divider-strong);
  pointer-events: none;
  clip-path: polygon(50% 0, 100% 22%, 100% 78%, 50% 100%, 0 78%, 0 22%);
}
.metric-label {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 4px 8px;
  /* 放不下时让**动作**换行，而不是把指标名拆成两行——指标名被拆开后
     两格的标题高度就对不齐了，而那正是这一排要避免的 ragged 感。 */
  flex-wrap: wrap;
  min-height: 22px;
  color: var(--text-muted);
  font-size: var(--fs-5);
}
.metric-label > span:first-child {
  white-space: nowrap;
}
/* Node.js 格可能要同时挂「自动安装」和「重新检测」两个动作（前者只在
   没探测到时出现）。挤不下就让它们换行，不要压字号或藏掉一个入口。 */
.metric-actions {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
  justify-content: flex-end;
}
.metric-value {
  overflow: hidden;
  margin-top: 3px;
  color: var(--text);
  font-size: var(--fs-5);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.metric-value--path {
  font-family: ui-monospace, monospace;
  font-weight: 400;
}
/* 指标格里的动作按钮：设计稿的 `.button.text-action` 是无底色、近零内边距、
   `color: var(--accent)` / 11px / 600 的一行小字。
   **颜色此前不一致**：「模型用量」带 `type="primary"` 走 accent 蓝，而
   「重新检测」与「打开」没带，于是三枚按钮里一枚蓝两枚黑——同一排三个同级
   入口、两套颜色。这里统一由 CSS 给，不再依赖模板上谁记得加 `type`。
   2026-10-28：「模型用量」按钮随用量详情迁到「用量分析」页，这一排只剩
   Node.js / 数据目录两枚动作，样式基线不动。 */
.metrics :deep(.el-button) {
  height: auto;
  padding-left: 4px;
  padding-right: 4px;
  color: var(--accent);
  font-size: var(--fs-5);
  font-weight: 600;
}
.metrics :deep(.el-button:hover),
.metrics :deep(.el-button:focus-visible) {
  color: var(--accent-strong);
}
/* 图标槽：设计稿 `.button-icon` 是 16×16 的方格（`.button-icon.ui-icon` 里
   `flex: 0 0 16px`），而 EP 的 `.el-icon` 默认 `font-size: inherit`——按钮
   11px 把图标一起缩到 11px，三个入口的图形小到认不出是检测 / 图表 / 文件夹。 */
.metrics :deep(.el-button .el-icon) {
  font-size: var(--fs-7);
}
@container (max-width: 799px) {
  .overview-grid {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: auto;
  }
  .kernel-card,
  .overview-grid > :deep(.diag-card--health),
  .overview-grid > :deep(.diag-card--activity),
  .overview-grid > :deep(.diag-card--attention) {
    grid-column: 1 / -1;
  }
}
</style>
