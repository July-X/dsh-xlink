<script setup>
// 应用骨架：侧栏 + 面板切换 + 全局浮层（进度 / 日志 / 事故），
// 以及启动时的事件监听、轮询与静默自检的编排。
import { computed, onMounted, onUnmounted, ref, watch, watchEffect } from 'vue';
import { invoke, listen } from './shell/bridge.js';
import { toast, toastError, confirmDialog, toastWithCheckbox } from './shell/notify.js';
import { renderErrors, clearRenderError, reloadPanel } from './shell/errors.js';
import { globalBusy, ioActive } from './shell/loading.js';
import {
  store,
  refreshAll,
  pollStatus,
  checkUpdates,
  showShellUpdateBanner,
  showIncident,
} from './store.js';
import { checkPluginUpdates } from './plugins/plugins.js';
import { openaiKeysRequested } from './plugins/openaiKeys.js';
import { loadInstances, loadKernelFamily } from './kernel/instance.js';
import { mcodeExperience } from './kernel/experience.js';
import { checkSkillUpdates } from './skills/skills.js';
import { refreshMemory } from './memory/memory.js';
import { refreshMcodeMemory } from './kernel/mcodeMemory.js';
import { refreshMemoryShares } from './memory/share.js';
import { loadUsageSummary } from './usage/usage.js';
import { applyNotificationStatus } from './incidents/notifications.js';
import { diagnosticStore } from './diagnostics/diagnostics.js';
import SideBar from './shell/SideBar.vue';
import HomeWhale from './shell/HomeWhale.vue';
import OverviewPanel from './shell/OverviewPanel.vue';
import { mcode, stopMcodeForExit, loadMcodeAvailableVersions } from './kernel/mcode.js';
import UsageAnalysisPanel from './usage/UsageAnalysisPanel.vue';
import VersionsPanel from './kernel/VersionsPanel.vue';
import PluginsPanel from './plugins/PluginsPanel.vue';
import SkillsPanel from './skills/SkillsPanel.vue';
import MemoryPanel from './memory/MemoryPanel.vue';
import HooksPanel from './hooks/HooksPanel.vue';
import LanTransferPanel from './lan-transfer/LanTransferPanel.vue';
import SettingsPanel from './shell/SettingsPanel.vue';
import ProgressOverlay from './shell/ProgressOverlay.vue';
import LogModal from './logs/LogModal.vue';
import IncidentModal from './incidents/IncidentModal.vue';
import PrecheckDialog from './plugins/PrecheckDialog.vue';
import SnapshotRestoreDialog from './diagnostics/SnapshotRestoreDialog.vue';
import DiagnosisShell from './diagnostics/DiagnosisShell.vue';
import DebugPanel from './shell/DebugPanel.vue';
import SessionSurfacePanel from './shell/SessionSurfacePanel.vue';
import StartupSplash from './shell/StartupSplash.vue';
import StartupSloganTagline from './shell/StartupSloganTagline.vue';
import StarReminder from './shell/StarReminder.vue';
import { showStarReminderIfDue, starReminderOn } from './shell/starReminder.js';
import { applyWindowsTextRendering, windowsTextRendering } from './shell/windowsTextRendering.js';
import { activeSession, activeSessionPoppedOut, applySessionPlacement, closeSessionSurface, openSessionSurface, visibleSessions } from './shell/sessionSurfaces.js';

// MiniMax 的可见性只有一份判据（kernel/experience.js）：构建包含这些能力，且
// 用户选择了体验。入口隐藏不影响运行状态、退出停机与已有数据的处理。
const PANELS = {
  overview: OverviewPanel,
  // 套餐用量 + 模型用量详情（2026-10-28 从概览页与两扇独立窗口聚合而来）。
  usage: UsageAnalysisPanel,
  versions: VersionsPanel,
  plugins: PluginsPanel,
  skills: SkillsPanel,
  memory: MemoryPanel,
  hooks: HooksPanel,
  lanTransfer: LanTransferPanel,
  settings: SettingsPanel,
};

// 标题栏鲸眼脉冲 = 业务活动指示：按钮触发的 IO（withLoading / withProgress）
// 或工作台启动编排进行中时点亮，全部结束后消失。后台轮询与静默自检不点亮。
//
// 扫光周期 7.68s、前 ~15%（约 1.15s）还在左侧淡入——若操作几百毫秒就完成，
// 脉冲会在扫进可视区之前被摘除（点了像没反应）。所以点亮后至少保持一个
// 最小可见窗口；操作本身超过该窗口时结束即消失。
const PULSE_MIN_MS = 2400;

const pulseOn = ref(false);
let pulseActivatedAt = 0;
let pulseOffTimer = null;

const busySignal = computed(() => ioActive.value || store.starting);
watch(busySignal, (active) => {
  if (active) {
    pulseActivatedAt = Date.now();
    if (pulseOffTimer) {
      clearTimeout(pulseOffTimer);
      pulseOffTimer = null;
    }
    pulseOn.value = true;
    return;
  }
  if (!pulseOn.value) return;
  const remain = Math.max(0, PULSE_MIN_MS - (Date.now() - pulseActivatedAt));
  pulseOffTimer = setTimeout(() => {
    pulseOffTimer = null;
    pulseOn.value = false;
  }, remain);
});

watchEffect(() => {
  document.body.classList.toggle('pulse-active', pulseOn.value);
});

// 面板背景鲸鱼：壳级装饰，首播与清理在 HomeWhale 里；这里只把「点空白背景」
// 的点击转成重播（控件与拖选文字结束的点击由 isBlankClick 排除）。
const whale = ref(null);
function onMainClick(event) {
  whale.value?.playOnClick(event);
}

let pollTimer = null;
let appDisposed = false;
const appUnlisteners = [];

function registerAppListener(event, handler) {
  let pending;
  try {
    pending = listen(event, handler);
  } catch {
    return;
  }
  if (!pending) return;
  Promise.resolve(pending)
    .then((unlisten) => {
      if (typeof unlisten !== 'function') return;
      if (appDisposed) {
        Promise.resolve(unlisten()).catch(() => {});
      } else {
        appUnlisteners.push(unlisten);
      }
    })
    .catch(() => {});
}

// 托盘完全退出确认：先应答 Rust 的请求，再弹确认框；未应答由原生确认兜底。
// 用户确认后先停内核（释放端口），再经 confirm_close_shell
// 销毁全部窗口并退出（Rust 侧负责收尾，不依赖 RunEvent::Exit 关窗）。
// pending 标记压住用户在弹窗期间重复选择退出的重入。
let quitConfirmPending = false;
async function onQuitConfirmRequest(event) {
  const payload = event && event.payload ? event.payload : {};
  if (payload.request_id) {
    try {
      if (!(await invoke('acknowledge_quit_request', { requestId: payload.request_id }))) return;
    } catch {
      // 原生端会在未应答时接手，避免同时弹出两份确认框。
      return;
    }
  }
  if (quitConfirmPending) return;
  const kernelRunning = !!payload.kernel_running;
  const mcodeRunning = !!payload.mcode_running;
  // 无法确认的旧记录不代表当前壳仍管理着进程，也不能断言进程已退出。
  const mcodeStale = !!payload.mcode_stale_record;
  const chatOpen = !!payload.official_chat_open;
  let title = payload.from_background ? '退出 Dsh-Xlink？' : '完全退出？';
  const runningItems = [];
  if (kernelRunning) runningItems.push('DeepSeek 工作台');
  if (mcodeRunning) runningItems.push('MiniMax 工作台');
  if (chatOpen) runningItems.push('官网网页版');
  let detail;
  if (runningItems.length > 0) {
    const hasWorkbench = kernelRunning || mcodeRunning;
    detail = `退出将停止 ${runningItems.join('、')}${hasWorkbench ? '（会中断未完成的任务）' : ''}，确认退出吗？`;
  } else {
    detail = '当前没有由本应用启动的运行中工作台，退出后将关闭所有窗口并退出后台常驻，确认退出吗？';
  }
  if (mcodeStale && !mcodeRunning) {
    detail = '无法确认上次 MiniMax 进程是否仍在运行（仅检测到残留记录），退出将保留该记录且不会自动结束未知进程。' + detail;
  }
  quitConfirmPending = true;
  return confirmDialog(title, detail, payload.from_background ? '退出' : '关闭并退出')
    .then((ok) => {
      if (!ok) return null;
      // 停内核失败时**不退出**：catch 只提示不 resolve，走下面的错误分支收口。
      // 旧写法把 catch 挂在内层，catch 返回 undefined 让 Promise 继续 resolve，
      // 于是 stop_kernel 失败后照样执行 confirm_close_shell——内核还在跑，
      // 主壳却已经销毁，用户既看不到端口被占也失去重新停止的入口。
      const stop = (mcodeRunning ? stopMcodeForExit() : Promise.resolve())
        .catch((e) => {
          toastError('停止 MiniMax 工作台失败：' + e + '，已取消退出');
          throw e;
        })
        .then(() => kernelRunning ? invoke('stop_kernel').catch((e) => {
          toastError('关闭工作台失败：' + e + '，已取消退出');
          throw e;
        }) : undefined);
      return stop
        .then(() => invoke('confirm_close_shell'))
        .catch((e) => {
          if (kernelRunning || mcodeRunning) {
            toastError('工作台可能仍在运行，请到对应页面停止后再退出', 6000);
            return;
          }
          // 旧记录的错误已包含下一步，不追加与实际状态不符的提示。
          if (mcodeStale) {
            toastError('退出失败：' + e, 6000);
            return;
          }
          toastError('退出失败：' + e + '，请稍后从菜单栏 / 托盘重试退出', 6000);
        });
    })
    .finally(() => {
      quitConfirmPending = false;
    });
}

function refreshActivePanelData() {
  if (document.hidden) return;
  if (store.activePanel === 'plugins') {
    // 插件页只剩更新检查这一个网络动作（失败静默、有 TTL）。
    checkPluginUpdates({ busy: false, toastOnUpdates: true });
  } else if (store.activePanel === 'skills') {
    checkSkillUpdates({ busy: false, toastOnUpdates: true });
  } else if (store.activePanel === 'memory') {
    // 记忆是本地文件，没有网络往返；切回来时静默重读一次，让别的入口
    // （工作台里的候选提交）改出来的结果出现在面板上。
    refreshMemory({ silent: true });
    if (mcode.view?.instance_id && mcode.view?.memory_profile) {
      refreshMcodeMemory();
      refreshMemoryShares();
    }
  } else if (store.activePanel === 'overview') {
    // 概览的「今日用量」读 usage store：窗口重新可见 / 切回页面时立即对一次
    // 账。概览页自己挂着 60s 定时刷新，但窗口从后台回来的那一刻正是用户要
    // 读数的那一刻，等下一个 tick 只会让页面上的数字继续差着。TTL 守卫兜底。
    //
    // 摘要只读内核数据；用量页由 `UsageWindow` 挂载时刷新详情和外部来源。
    loadUsageSummary();
  }
}

watch(() => store.activePanel, refreshActivePanelData);
watch(
  [windowsTextRendering, () => store.activePanel],
  ([, panel]) => applyWindowsTextRendering(panel !== 'sessions'),
  { immediate: true, flush: 'sync' },
);
watch(visibleSessions, (sessions) => {
  // 没有打开的会话表面（工作台 / 官网网页版）时，会话页没有可看的东西。
  if (!sessions.length && store.activePanel === 'sessions') store.activePanel = 'overview';
});
watch(globalBusy, (busy, previous) => {
  if (previous && !busy) refreshActivePanelData();
});

const hasEmbeddedSession = computed(() =>
  store.activePanel === 'sessions' && !!activeSession.value && !activeSessionPoppedOut.value,
);
function maybeShowStarReminder() {
  if (!hasEmbeddedSession.value) showStarReminderIfDue();
}
watch([hasEmbeddedSession, starReminderOn], maybeShowStarReminder);

function onVisibilityChange() {
  if (!document.hidden) {
    pollStatus();
    refreshActivePanelData();
    maybeShowStarReminder();
  }
}

// 体验入口关着时不读内核选择：三个绑定页都按 DSH 展示。开关在设置页即时
// 生效，所以开启后要补读一次——否则后开的切换器会停在「没有选择」的禁用态。
// MiniMax 的官方版本列表也在这时静默预取一次，与 DSH 的 `checkUpdates(false)`
// 同一口径：版本页进入 / 切回只读缓存，不再自动重拉；手动刷新才重新请求。
watch(
  mcodeExperience,
  (enabled) => {
    if (enabled) {
      loadKernelFamily();
      loadMcodeAvailableVersions();
    }
  },
  { immediate: true },
);

onMounted(() => {
  maybeShowStarReminder();
  // 先完成首屏状态刷新，再让 Rust 确认新 Shell 已经能运行；Windows
  // 只有这一步之后才会清理更新前的安装目录和 updater 临时文件。
  refreshAll()
    .then(() => invoke('confirm_shell_ready'))
    .catch((e) => toastError('更新后的旧版本清理未完成：' + e, 6000));

  // 实例注册表：插件页「所有实例」tab 与概览页的当前实例上下文都消费这份
  // 列表，在根组件保证它启动即加载。
  loadInstances().catch(() => {});

  // 内核发布列表：启动静默拉一次，用户进内核版本页时列表已经就位，不必先点
  // 一下「检查更新」。静默路径的失败处理见 store.js 的 checkUpdates 注释
  // （不弹提示、不清空已有列表）。后端有 60 秒进程缓存，用户刚开就手动点
  // 「检查更新」不会打第二次网络。
  //
  // 一条已知边界：`--autostart` 启动时窗口是收起的，此时发出来的 toast
  // 用户看不见、到点自消。数据本身不受影响——他打开应用进内核版本页就能
  // 看到那一版与「安装」按钮，提示只是顺手指个路，不是唯一入口。
  checkUpdates(false);

  // 状态轮询：窗口隐藏时整个跳过；重新可见时立即补一轮。
  pollTimer = setInterval(pollStatus, 2500);
  document.addEventListener('visibilitychange', onVisibilityChange);

  // 外壳后台检查到新版后广播此事件；手动按钮覆盖按需检查。
  registerAppListener('shell-update-available', (e) =>
    showShellUpdateBanner(e.payload.available, e.payload.channel)
  );
  // 两平台（2026-10-02 起统一）：标题栏的关闭都只是把窗口收进后台——macOS
  // 收进菜单栏、Windows 收进通知区域（内核与工作台继续运行，任务栏与 Dock
  // 不再保留一个点了没反应的条目）。提示只能在窗口可见时讲：收起那一刻
  // 窗口已经隐藏，页内 toast 渲染在那里没人看得见（P1-3），所以 Rust 改为在
  // **从后台恢复**时补发这个事件，此刻说清"刚才去哪了、怎么再找回来"才有意义。
  //
  // 恢复一定是用户点常驻图标（或拉工作台拉绳）主动做出来的，他刚证明自己知道
  // 怎么把窗口叫回来，重复讲只会挡视线：Rust 侧只在本进程发生过一次用户收起
  // （关窗 / Windows 最小化）之后的**第一次恢复**补发这个事件——登录自启的
  // 隐藏不算用户动作，开机后第一次唤回是静默的。其余恢复一律静默。
  //
  // toast 上带「不再提示」勾选（2026-10-05 用户要求）：勾选写 localStorage
  // （跨启动保留；dev 与 release 两个 webview 各存各的，偏好天然分壳），
  // 此后这个壳里该提示永远静默。停留给到 8 秒，用户得有时间注意到勾选框。
  const RESTORE_HINT_SUPPRESSED_KEY = 'restore-hint-suppressed';
  registerAppListener('shell-restored-from-background', () => {
    if (localStorage.getItem(RESTORE_HINT_SUPPRESSED_KEY) === '1') return;
    toastWithCheckbox(
      '窗口已收进后台继续运行；点菜单栏 / 托盘鲸鱼图标可重新打开，右键可退出',
      '不再提示',
      () => localStorage.setItem(RESTORE_HINT_SUPPRESSED_KEY, '1'),
      8000
    );
  });
  registerAppListener('harness-fault', (e) => {
    showIncident(e && e.payload);
    refreshAll();
  });
  registerAppListener('request-quit-confirm', onQuitConfirmRequest);
  registerAppListener('session-surface-opened', ({ payload }) => {
    if (openSessionSurface(payload)) store.activePanel = 'sessions';
  });
  registerAppListener('session-surface-placement', ({ payload }) => applySessionPlacement(payload));
  registerAppListener('session-surface-closed', ({ payload }) => closeSessionSurface(payload));
  // 工作台设置页的「打开 dsh-xlink 管理面板」：切到插件页，并由面板打开
  // OpenAI Key 管理对话框。命令已经在 Rust 侧把主窗口提到前台。
  registerAppListener('open-openai-keys-manager', () => {
    store.activePanel = 'plugins';
    openaiKeysRequested.value = true;
  });
  // 任务完成通知的状态由 Rust 侧持有（角标也在那边），它每次变化都会广播
  // 一份快照；面板据此自动刷新未读数，不需要用户点「刷新」。
  registerAppListener('notification-status', (e) => applyNotificationStatus(e && e.payload));
  // 「点通知横幅回到工作台」失败——**只在内核本来该能打开工作台时才会来**
  // （端口被无关程序占着、改过端口、建窗失败…）。交接是静默的，窗口没动时用户
  // 只会以为"点了没反应"，所以 Rust 已把管理面板叫回前台，这里负责把他为什
  // 么还在面板上、该做什么讲清楚。内核压根没跑时**不发这个事件**：那种情况下
  // 点任务栏启动项是日常动作，此刻只是没有工作台，概览页上就有「启动工作台」
  // 按钮（判据见 notify/activate.rs 的 announce_failure）。
  registerAppListener('workbench-activate-failed', (e) => {
    const reason = String((e && e.payload) || '未知原因');
    toastError(
      `无法切换到工作台：${reason}。可在概览页查看状态，重新启动后对话记录不会丢失`,
      8000
    );
  });

  // 目录与更新检查（插件 / 技能）由 activePanel watcher 按需触发；桌面端自身的
  // 更新检查由 Rust 后台任务负责（updater::spawn_background_check，setup 里起），
  // 不走前端。内核发布列表的启动自检在上面 onMounted 里发一次。
});

onUnmounted(() => {
  appDisposed = true;
  if (pollTimer) clearInterval(pollTimer);
  pollTimer = null;
  if (pulseOffTimer) clearTimeout(pulseOffTimer);
  pulseOffTimer = null;
  for (const unlisten of appUnlisteners.splice(0)) {
    try {
      Promise.resolve(unlisten()).catch(() => {});
    } catch {
      // 监听器可能已被 WebView 提前拆掉。
    }
  }
  document.removeEventListener('visibilitychange', onVisibilityChange);
});
</script>

<template>
  <div class="app-shell">
    <div v-if="renderErrors.message" class="render-error-fallback">
      <el-alert
        type="error"
        :closable="false"
        show-icon
        :title="renderErrors.title"
        :description="renderErrors.message"
      />
      <div class="render-error-actions">
        <el-button type="primary" size="small" @click="reloadPanel">重新加载</el-button>
        <el-button size="small" @click="clearRenderError">忽略并继续</el-button>
      </div>
    </div>
    <div class="layout">
      <SideBar />
      <div class="main-view" @click="onMainClick($event)">
        <main>
          <!-- 内核族不再有页面级闸门：顶部那条页签条整条删掉了（内核维度是
               与内核指向性绑定的几张卡的属性，不是整页的属性）。读不到选择时
               页面照常渲染，错误由那几页自己的切换器就地说明。 -->
          <!-- 原生层不参加 DOM 动画，直接测量最终位置。 -->
          <SessionSurfacePanel v-if="store.activePanel === 'sessions'" />
          <Transition v-else name="panel" mode="out-in">
            <component :is="PANELS[store.activePanel]" :key="store.activePanel" />
          </Transition>
        </main>
        <!-- 所有功能页底部 slogan：启动视频结束后从画面中心飞入并常驻。挂在
             动态面板之外，切页不重挂、不重播；绝对定位在 `.main-view` 内，
             不跟 main 滚动。 -->
        <StartupSloganTagline />
      </div>
      <!-- 面板的像素鲸鱼背景：每个菜单页都能点空白触发，位置与图层在 theme.css 的 `.home-whale`。 -->
      <HomeWhale ref="whale" />
    </div>
    <ProgressOverlay />
    <StarReminder v-if="!hasEmbeddedSession" />
    <LogModal />
    <IncidentModal />
    <PrecheckDialog />
    <SnapshotRestoreDialog />
    <DebugPanel />
    <!-- 诊断层覆盖当前面板：启动失败时用户正要回到日志 / 换端口 / 回退快照，
         另开窗口会让这些动作变成跨窗口来回拖。放在最后，z-index 高于
         进度浮层与事故弹窗——用户点它就是要压住那些。 -->
    <DiagnosisShell v-if="diagnosticStore.active" />
    <!-- 启动序列叠在整棵面板之上但不参与挂载：内容按原顺序初始化、在遮罩下加载。
         只在主壳 App 里挂载，日志 / 用量 / 套餐副窗与官网页签栏不会出现。 -->
    <StartupSplash />
  </div>
</template>
