<script setup>
// 设置：Web UI 端口、任务完成通知，以及一张「环境回退与诊断」。
// 套餐用量查询不设卡：「用量分析」页的套餐卡已提供数据展示 / 刷新 / 测试入口，
// 凭据本身在工作台模型设置里维护。内置补丁（内核补丁 / 小插件）入口已隐藏——最新
// 补丁的「应用 / 撤销」机制已于 2026-10-11 整体删除：唯一内置的 dsh-file-perf
// 自 0.1.2-alpha.2 起已被官方内核采纳（适用窗口只剩 0.1.1-rc.1/rc.2 两个版本），
// 而这个页面的应用入口更早就没了。`plugins/patches.rs` 只留 `applied_patch_ids`
// 一条只读缝——打过分的老用户磁盘上的 state.json 还在，环境指纹要把它算进去。
//
// 卡片顺序：设置 → 任务通知 → 环境回退与诊断。
// 后一张是**故障时才用得上的兜底**，不是日常要看的东西：概览页是开机第一屏，
// 在那儿常年摆着两个「一切正常」的空态卡既占地方又稀释真正要看的内容（当前内核、
// 用量、额度）。环境回退点、深入排查与启动诊断集中在这张卡里。
import PageHeadIcon from './PageHeadIcon.vue';
import { mcode, refreshMcodeStatus, saveMcodePorts } from '../kernel/mcode.js';
import { mcodeExperience, setMcodeExperience } from '../kernel/experience.js';
import { refreshAcpSettings } from '../acp/acp.js';
import GeminiPresetSettings from '../acp/GeminiPresetSettings.vue';
import { invoke } from './bridge.js';
import { confirmDialog, toastError, toastSuccess } from './notify.js';
import { computed, onMounted, ref, watch } from 'vue';
import { Bell, Brush, Check, Clock, Headset, InfoFilled, Lock, Monitor } from '@element-plus/icons-vue';
import { theme, themeOptions, setTheme } from './theme.js';
import { setWindowsTextRendering, windowsTextRendering } from './windowsTextRendering.js';
import { Sun as SunIcon, Moon as MoonIcon, Monitor as MonitorIcon, Sparkles as SparklesIcon } from '@lucide/vue';
import { store, saveSettings, currentUpdateChannel, setUpdateChannel } from '../store.js';
import { setStarReminderEnabled, starReminderOn } from './starReminder.js';
import EnvironmentDiagnosticsCard from './EnvironmentDiagnosticsCard.vue';
import GlobalAgentsCard from './GlobalAgentsCard.vue';
import {
  notificationStore,
  refreshNotificationStatus,
  saveNotificationSettings,
  markNotificationsRead,
  sendTestNotification,
  testNotificationSound,
  formatNotifyTime,
  formatNotifyDuration,
} from '../incidents/notifications.js';
import { globalBusy, isLoading, withLoading } from './loading.js';
import {
  autostartStore,
  refreshAutostartStatus,
  setAutostartEnabled,
  setAutostartKernel,
} from './autostart.js';
import { avTrustStore, refreshAvTrustStatus, setAvExclusion } from './avTrust.js';
import { tildePath } from './labels.js';
import { adoptDraft } from './portDrafts.js';

const themeIcons = { light: SunIcon, dark: MoonIcon, system: MonitorIcon };
// 这一页是公共页：不读内核状态（内核维度已从页面级降到控件级）。体验入口开启时
// 两个内核的端口都在同一张卡上；关掉只隐藏 MiniMax 那一组，DSH 照旧。
watch(() => [store.activePanel, mcodeExperience.value], ([panel, experience]) => {
  if (panel === 'settings' && experience) refreshMcodeStatus();
}, { immediate: true });
// Defender 排除项卡只在 Windows 出现（后端 av_trust_status 的 supported）。这里用
// main.js 同步打在 body 上的平台类决定「环境回退与诊断」落哪栏——不用异步的
// avTrustStore.supported，免得首帧先画在一栏、状态回来后整张卡跳到另一栏。
const isWindowsPlatform = document.body.classList.contains('platform-windows');
const WINDOWS_RENDERING_LABEL = '字体显示优化（Beta）';
const GRAYSCALE_AA_LABEL = '灰度抗锯齿（Beta）';
const GRAYSCALE_AA_RESTART_HINT = '重启 dsh-xlink 后生效。';
const port = ref(undefined);
// 固定值（默认 web）：保存时仍要原样回传，否则 Rust 侧的合并会把 profile 覆盖。
const profile = ref('');
// MiniMax 的两个回环端口属于当前实例；与 DSH 的 port 分开存，避免两套语义串台。
const mcodePort = ref(undefined);
const mcodeMiniappPort = ref(undefined);
// 后端回填的那份值：只有输入框里的值真的变了才再存一次，否则用户改的是 DSH 的
// 端口、却因为顺带把 MiniMax 那份也写了一遍而多弹一句「MiniMax 端口已保存」。
const savedMcodePorts = ref('');
// 逐字段草稿标记和编辑版本：旧保存响应不能解除提交后产生的新草稿。
const portDirty = ref(false);
const mcodePortDirty = ref(false);
const mcodeMiniappDirty = ref(false);
const portsDirty = computed(() => portDirty.value || mcodePortDirty.value || mcodeMiniappDirty.value);
let portRevision = 0;
let mcodePortRevision = 0;
let mcodeMiniappRevision = 0;

// 初始与外部变化时回写输入框；有草稿的字段跳过，避免轮询把未保存的输入覆盖掉。
watch(
  () => store.view && store.view.settings,
  (settings) => {
    if (!settings) return;
    profile.value = settings.profile || '';
    adoptDraft(port, portDirty, settings.port);
  },
  { immediate: true }
);

// MiniMax 端口跟着实例状态走；保存后重新拉状态同样靠这条回填。体验入口藏起来时
// 表单整组 v-if 掉，但输入框里的草稿还在——这段期间不拿轮询值覆盖它。
watch(
  [() => mcode.view, mcodeExperience],
  ([view, experience]) => {
    if (!view) return;
    savedMcodePorts.value = `${view.port}/${view.miniapp_port}`;
    if (!experience) return;
    adoptDraft(mcodePort, mcodePortDirty, view.port);
    adoptDraft(mcodeMiniappPort, mcodeMiniappDirty, view.miniapp_port);
  },
  { immediate: true }
);

// 一张卡上摆着两个内核的端口，一个保存按钮把两套各存各的：DSH 存端口 +
// profile，MiniMax 存它自己实例的两个端口，互不覆盖。两条命令各发各的提示，
// 不合并：一半成功一半失败时，成功的那个不会被说成没保存。
function onSavePorts() {
  return withLoading('savePorts', async () => {
    // 点击时捕获整张卡；等待 DSH 保存期间的新编辑不属于这次提交。
    const submittedPort = port.value;
    const submittedMcodePort = mcodePort.value;
    const submittedMiniappPort = mcodeMiniappPort.value;
    const revisions = [portRevision, mcodePortRevision, mcodeMiniappRevision];
    const hasMiniMaxPorts = mcodeExperience.value &&
      Number.isInteger(submittedMcodePort) && Number.isInteger(submittedMiniappPort);
    const saveMiniMax = `${submittedMcodePort}/${submittedMiniappPort}` !== savedMcodePorts.value;
    const saved = await saveSettings(submittedPort, profile.value);
    if (saved && portRevision === revisions[0]) portDirty.value = false;
    if (hasMiniMaxPorts) {
      // 与已保存快照相同则无需重复写入，仍确认本次点击提交的草稿。
      const done = !saveMiniMax || await saveMcodePorts(submittedMcodePort, submittedMiniappPort);
      if (done) {
        if (mcodePortRevision === revisions[1]) mcodePortDirty.value = false;
        if (mcodeMiniappRevision === revisions[2]) mcodeMiniappDirty.value = false;
      }
    }
  });
}

// 开关的语义只写在 ⓘ 里，面板上常驻的只有名称、状态词与开关。
const EXPERIENCE_NOTE = '开启后显示 MiniMax 相关入口，不会自动安装或启停服务。';
const ACP_NOTE = '调用你本机已安装的官方 Antigravity CLI，不读取或保存账号凭据。开启后 Gemini 才会出现在工作台模型菜单；角色跟随 DSH 当前预设，记忆与固定工具在工作台的「设置 → 模型」页尾查看。关闭后模型菜单不再显示 Gemini，已保存配置保留。';

// 关闭入口本身没有副作用，但「什么都不会发生」只在工作台没跑、也没有共享授权时
// 成立：任一项读出来为真就说明仍可能生效；读不出来时按同一方向提示「无法确认」，
// 不能显示成已停止或没有授权。确认才保存 false，取消不动状态。
const EXPERIENCE_CLOSE_TITLE = '隐藏 MiniMax 入口？';
const EXPERIENCE_CLOSE_BASE = '隐藏入口不会停止服务，也不会删除数据或取消记忆共享。';
const EXPERIENCE_CLOSE_ACTIVE = '\n当前 MiniMax 工作台仍在运行，或仍有已开启的记忆共享；如需停止服务或取消共享，请前往「概览」或「记忆」页处理。';
const EXPERIENCE_CLOSE_UNKNOWN = '\n暂时无法确认 MiniMax 运行状态；隐藏后可随时在此重新开启。';

async function experienceCloseDetail() {
  let active = false;
  let unknown = false;
  await refreshMcodeStatus();
  if (mcode.error) unknown = true;
  else if (mcode.view?.running) active = true;
  try {
    const module = await invoke('memory_module_status');
    // `warning` 非空 = 授权落盘但当前实例 / profile 已不匹配：enabled 是 false，
    // 旧授权却仍在盘上，关闭入口同样要按「仍可能生效」提示。
    if (module?.enabled || module?.warning) active = true;
  } catch {
    unknown = true;
  }
  try {
    const shares = await invoke('list_all_memory_shares');
    if (Array.isArray(shares) && shares.length > 0) active = true;
  } catch {
    unknown = true;
  }
  if (active) return EXPERIENCE_CLOSE_BASE + EXPERIENCE_CLOSE_ACTIVE;
  if (unknown) return EXPERIENCE_CLOSE_BASE + EXPERIENCE_CLOSE_UNKNOWN;
  return null;
}

// 体验开关即时保存，不经过「保存配置」。setMcodeExperience 只在成功后回显，失败
// 已由它自己提示，开关读的是 store 真值，会自己弹回原值。
function onToggleExperience(enabled) {
  return withLoading('mcodeExperience', async () => {
    if (!enabled) {
      const detail = await experienceCloseDetail();
      if (detail && !(await confirmDialog(EXPERIENCE_CLOSE_TITLE, detail, '仅隐藏入口'))) return;
    }
    await setMcodeExperience(enabled);
  });
}

// 灰度抗锯齿必须持久化到 Rust：它要在下一次启动、任何 WebView2 环境创建之前
// 被读出来。当前进程改不了渲染参数，所以保存成功后只提示重启，绝不静默重启。
// 开关的回显读 store 真值；保存失败时它自然弹回原值。
const grayscaleAntialiasing = computed(
  () => store.view?.settings?.grayscale_antialiasing === true
);
function onToggleGrayscaleAntialiasing(enabled) {
  return withLoading('grayscaleAntialiasing', async () => {
    try {
      const applied = await invoke('set_grayscale_antialiasing', { enabled: !!enabled });
      if (store.view?.settings) store.view.settings.grayscale_antialiasing = applied;
      toastSuccess('已保存。' + GRAYSCALE_AA_RESTART_HINT);
    } catch (e) {
      toastError('灰度抗锯齿设置未保存：' + e);
    }
  });
}

const updateChannel = computed(currentUpdateChannel);
function onUpdateChannelChange(value) {
  return withLoading('updateChannel', async () => {
    try {
      await setUpdateChannel(value);
    } catch (e) {
      toastError('更新通道未保存：' + e);
    }
  });
}

// 进入设置页时刷新通知与自启状态（事件流连接可能已经变化，登录项也可能被
// 用户在系统设置里改过）。Defender 排除项同理：启动时那次自动加入是异步的，
// 用户可能在它跑完之后才切到设置页。
watch(
  () => store.activePanel,
  (panel) => {
    if (panel === 'settings') {
      refreshNotificationStatus();
      refreshAutostartStatus();
      refreshAvTrustStatus();
      refreshAcpSettings();
    }
  },
  { immediate: true }
);

// 角标画在哪：Rust 回报的平台字符串决定文案。
const badgeTarget = computed(() => {
  if (notificationStore.platform === 'macos') return 'Dock 图标';
  if (notificationStore.platform === 'windows') return '任务栏图标';
  return '应用图标';
});

// dev 专用自检入口（`store.devUi`）：release 预览打开后这个字段也是 false。
const isDevBuild = computed(() => store.devUi);
const testNote = ref('');

async function onTestNotification() {
  testNote.value = '';
  const ok = await sendTestNotification();
  if (ok) {
    testNote.value =
      `已模拟一次任务完成：${badgeTarget.value}上的角标已更新，系统通知已发出。` +
      '没看到气泡时，请在系统通知设置里允许 dsh-xlink。';
  }
}

// 当前状态的一句话。四种结果要说清，因为用户下一步的动作不同：已加入 → 什么
// 都不用做；被拒 / 已移除 → 不会再自动加，要加得自己点；失败 → 隔一天再自动试。
// 2026-11-02 精简：时间戳与结果压到一行，逗号替掉括号。
const avSummary = computed(() => {
  if (!avTrustStore.supported) return avTrustStore.platformNote || '本平台不需要。';
  if (!avTrustStore.defenderPresent) return '本机未检测到 Microsoft Defender，无需设置。';
  if (!avTrustStore.defenderRealtime) return 'Microsoft Defender 未启用（可能由其他安全软件防护），请在对应安全软件中添加信任。';
  const last = avTrustStore.last;
  if (!last) return '尚未添加，启动应用时会自动请求一次管理员授权。';
  switch (last.outcome) {
    case 'applied':
      return `已加入 · ${last.at}`;
    case 'removed':
      return `已移除 · ${last.at}，之后不会再自动加入。`;
    case 'declined':
      return `上次未获得管理员授权 · ${last.at}，不会再自动尝试；要加请点下面的按钮。`;
    default:
      return `上次加入失败 · ${last.at}：${last.detail}`;
  }
});

// 每个目录的排除状态。**只能按后端记下的账说**：Defender 的排除项清单要管理员
// 才读得到，普通用户读不动，所以这里不说「我查了系统」，只说「本程序加过没有」。
function avTargetState(target) {
  if (!target.exists) return '目录还不存在';
  const paths = (avTrustStore.last && avTrustStore.last.paths) || [];
  return paths.includes(target.path) ? '已加入' : '未加入';
}

// 两颗动作按钮的可用性。都亮着会让人以为可以反复点，实际重复点只是把同一个值
// 再写一遍（还要再弹一次 UAC）。判据只认后端记的账（avTargetState），不在前端
// 另存一份「加过没有」。
const avCanAct = computed(
  () =>
    avTrustStore.supported &&
    avTrustStore.defenderPresent &&
    avTrustStore.defenderRealtime &&
    !globalBusy.value,
);
const avTargetMissing = computed(
  () => !avTrustStore.targets.length || !avTrustStore.targets[0].exists,
);
const avAddedCount = computed(
  () => avTrustStore.targets.filter((target) => avTargetState(target) === '已加入').length,
);
const avAllExcluded = computed(
  () => avTrustStore.targets.length > 0 && avAddedCount.value === avTrustStore.targets.length,
);
const avAddDisabled = computed(() => !avCanAct.value || avTargetMissing.value || avAllExcluded.value);
const avRemoveDisabled = computed(() => !avCanAct.value || avAddedCount.value === 0);
const avAddHint = computed(() => {
  if (avTargetMissing.value) return '数据目录尚未创建，暂无需添加';
  if (avAllExcluded.value) return '已添加到 Defender 排除项，无需重复操作';
  if (!avCanAct.value) return avSummary.value;
  return '将弹出管理员权限请求，请点击「是」';
});
const avRemoveHint = computed(() => {
  if (avAddedCount.value === 0) return '尚未添加排除项，无需移除';
  if (!avCanAct.value) return avSummary.value;
  return '移除后，Defender 将恢复扫描该数据目录';
});
// 页头说明收进标题旁的 ⓘ（Kami 合同 §3.1）。
const PAGE_DESC = '调整外观、服务端口、开机自启、更新与提醒。';
</script>

<template>
  <section class="panel">
    <div class="page-head">
      <div class="page-head__text"><PageHeadIcon :page="'settings'" />
        <h1 class="page-title">设置</h1>
        <el-tooltip placement="bottom-start" :show-after="80" effect="dark" :content="PAGE_DESC">
          <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="PAGE_DESC"><InfoFilled /></el-icon>
        </el-tooltip>
      </div>
    </div>
    <!-- 宽版（1040）下单列会让每一张卡右边空掉半屏，所以按设计稿分两列：
         左列是「这台壳本身怎么跑」（工作台端口、后台常驻、自启、Defender 排除项），
         右列是「对外的表现 + 出问题才动」（外观、任务通知、环境回退与诊断）。
         用的是全局的 .page-layout / .page-layout__col 原语。

         「环境回退与诊断」的位置按平台分——Defender 排除项卡只在 Windows 出现：
           · Windows：左栏已有三张，它留在右栏末尾（2026-11-02 的配平：左三右三）。
           · 非 Windows：左栏少一张、底部空出一大截（2026-11-05 用户报），它改落
             左栏末尾补位（2026-10-08 曾按「排查入口别被通知告警压走」放在同一位置）。
         它因此抽成 `EnvironmentDiagnosticsCard.vue`，两栏各有一个互斥的条件挂载点；
         位置经过记在 docs/ui/panel-decisions.md。
         **入口一个没少**：恢复 / 开始排查 / 停止仍留在自己那一行的动作区。 -->
    <div class="page-layout">
      <div class="page-layout__col">
    <!-- 工作台卡两个内核共用：同一张卡、同一个 el-form 与保存按钮。
         端口字段两套都在——DSH 是 Web UI 端口，MiniMax 是它自己实例的工作台端口
         + App 端口（后两行只在体验入口开启时出现）。这一页是公共页，不读内核状态，
         所以两套端口不跟着选中项分叉。整卡 v-if 换掉会逼出两套重复表单。 -->
    <div class="card">
      <h2 class="card-title-with-tip">
        <span class="card-title-icon" aria-hidden="true"><el-icon><Monitor /></el-icon></span>
        工作台
        <el-tooltip placement="bottom-start" :show-after="80">
          <template #content>
            <div class="card-info-tooltip">
              {{ mcodeExperience
                ? '修改端口后，需重启对应工作台生效。Node.js 环境可在「概览」页查看。'
                : '修改端口后，需重启工作台生效。Node.js 环境可在「概览」页查看。' }}
            </div>
          </template>
          <el-icon class="card-info-icon" tabindex="0" role="note" aria-label="工作台端口说明"><InfoFilled /></el-icon>
        </el-tooltip>
      </h2>
      <el-form
        class="settings-form settings-ports-form"
        label-width="112px"
        label-position="left"
      >
        <!-- 体验开关即时保存，只控制入口显示，不影响下面的端口配置。 -->
        <div class="settings-experience">
          <span class="settings-experience__name">
            <span class="minimax-wordmark">MiniMax</span> 内核体验
            <span class="origin-chip settings-experience-chip">Beta</span>
            <el-tooltip placement="bottom-start" :show-after="80">
              <template #content>
                <div class="card-info-tooltip">{{ EXPERIENCE_NOTE }}</div>
              </template>
              <el-icon class="card-info-icon" tabindex="0" :aria-label="EXPERIENCE_NOTE"><InfoFilled /></el-icon>
            </el-tooltip>
          </span>
          <span class="settings-experience__action">
            <el-switch
              :model-value="mcodeExperience"
              :loading="isLoading('mcodeExperience')"
              :disabled="globalBusy"
              aria-label="MiniMax 内核体验"
              @change="onToggleExperience"
            />
          </span>
        </div>
        <fieldset class="settings-port-group settings-acp-group">
          <legend>
            <span class="gemini-wordmark">Gemini · Antigravity</span>
            <span class="settings-port-kind">Beta</span>
            <el-tooltip placement="bottom-start" :show-after="80">
              <template #content>
                <div class="card-info-tooltip">{{ ACP_NOTE }}</div>
              </template>
              <el-icon class="card-info-icon" tabindex="0" :aria-label="ACP_NOTE"><InfoFilled /></el-icon>
            </el-tooltip>
          </legend>
          <GeminiPresetSettings />
        </fieldset>
        <fieldset class="settings-port-group">
          <legend><span class="deepseek-wordmark">DeepSeek</span></legend>
          <el-form-item label="Web UI 端口">
            <div class="btn-row settings-port-row">
              <el-input-number
                v-model="port"
                v-on:update:model-value="portDirty = true; portRevision++"
                aria-label="DeepSeek Web UI 端口"
                class="settings-port"
                :min="1024"
                :max="65535"
                :precision="0"
                controls-position="right"
              />
            </div>
          </el-form-item>
        </fieldset>
        <fieldset v-if="mcodeExperience" class="settings-port-group settings-port-group--experimental">
          <legend><span class="minimax-wordmark">MiniMax</span> <span class="settings-port-kind">Beta 内核</span></legend>
          <el-form-item label="Web UI 端口">
            <div class="btn-row settings-port-row">
              <el-input-number
                v-model="mcodePort"
                v-on:update:model-value="mcodePortDirty = true; mcodePortRevision++"
                aria-label="MiniMax Web UI 端口"
                class="settings-port"
                :min="1024"
                :max="65535"
                :precision="0"
                controls-position="right"
              />
            </div>
          </el-form-item>
          <el-form-item label="App 端口">
            <div class="btn-row settings-port-row">
              <el-input-number
                v-model="mcodeMiniappPort"
                v-on:update:model-value="mcodeMiniappDirty = true; mcodeMiniappRevision++"
                aria-label="MiniMax App 端口"
                class="settings-port"
                :min="1024"
                :max="65535"
                :precision="0"
                controls-position="right"
              />
            </div>
          </el-form-item>
        </fieldset>
        <!-- 文案是「保存配置」而不是「保存设置」（设计说明 §5）：它保存的是
             **这张卡上摆着的端口**（DSH 另带 profile 名）。叫「保存设置」会让人
             以为它管的是整个设置页，而下面那些开关是各自即时生效的。
             按钮单独占一行：它存的是上面两套端口，挂在其中一行的格子里会让人
             以为它只存那一个。 -->
        <el-form-item label-width="0" class="settings-port-actions">
          <div class="btn-row">
            <el-button
              type="primary"
              :icon="Check"
              :loading="isLoading('savePorts')"
              :disabled="globalBusy || !portsDirty"
              @click="onSavePorts"
            >
              保存端口
            </el-button>
            <span v-if="portsDirty" class="muted">有未保存更改</span>
          </div>
        </el-form-item>
      </el-form>
    </div>

    <div class="card">
      <h2 class="card-title-with-tip">
        <span class="card-title-icon" aria-hidden="true"><el-icon><Clock /></el-icon></span>
        后台常驻
        <el-tooltip placement="bottom-start" :show-after="80">
          <template #content>
            <div class="card-info-tooltip">
              关闭窗口后应用会留在后台继续运行，可从菜单栏 / 托盘图标重新打开或退出。
              <br />
              「开机自启动」仅在后台静默启动应用；同时开启「开机启动工作台」才会在开机时自动启动工作台。
            </div>
          </template>
          <el-icon class="card-info-icon" tabindex="0" role="note" aria-label="后台常驻说明"><InfoFilled /></el-icon>
        </el-tooltip>
      </h2>
      <el-form class="notify-form" label-width="152px" label-position="left">
        <el-form-item label="关窗后留在后台">
          <div class="notify-inline">
            <el-tag size="small" type="info" effect="plain">默认开启</el-tag>
            <span class="muted">关闭窗口后留在托盘 / 菜单栏运行</span>
          </div>
        </el-form-item>
        <el-form-item label="开机自启动">
          <el-switch
            :model-value="autostartStore.enabled"
            :loading="isLoading('autostartSet')"
            @change="(value) => setAutostartEnabled(value)"
          />
        </el-form-item>
        <el-form-item label="开机启动工作台">
          <div class="notify-inline">
            <el-switch
              :model-value="autostartStore.kernel"
              :disabled="!autostartStore.enabled"
              :loading="isLoading('autostartSetKernel')"
              @change="(value) => setAutostartKernel(value)"
            />
            <span v-if="!autostartStore.enabled" class="muted">需先开启开机自启动</span>
          </div>
        </el-form-item>
      </el-form>
      <el-alert
        v-if="autostartStore.note"
        :title="autostartStore.note"
        type="warning"
        :closable="false"
        show-icon
      />
    </div>

    <!-- Defender 排除项：只在 Windows 显示。启动后由 Rust 侧自动把整个
         `~/.dsh-xlink` 数据主目录加入一次（`shell::av_trust::spawn_auto`），
         这张卡只负责说清现状 + 撤销。路径读后端返回的真值，前端不写死目录。 -->
    <div v-if="avTrustStore.supported" class="card">
      <h2 class="card-title-with-tip">
        <span class="card-title-icon" aria-hidden="true"><el-icon><Lock /></el-icon></span>
        Defender 排除项
        <el-tooltip placement="bottom-start" :show-after="80">
          <template #content>
            <div class="card-info-tooltip">
              将数据目录加入 Microsoft Defender 排除项，可明显加快工作台启动速度；添加时会请求管理员权限。
            </div>
          </template>
          <el-icon class="card-info-icon" tabindex="0" role="note" aria-label="Defender 排除项说明"><InfoFilled /></el-icon>
        </el-tooltip>
      </h2>
      <div class="av-trust-body">
        <p class="av-trust-state">{{ avSummary }}</p>
        <div class="av-trust-paths">
          <div class="av-trust-path" v-for="target in avTrustStore.targets" :key="target.path">
            <span class="av-trust-path__label">{{ target.label }}</span>
            <span class="av-trust-path__value" :title="target.path">{{ tildePath(target.path) }}</span>
            <span class="av-trust-path__state">{{ avTargetState(target) }}</span>
          </div>
          <p v-if="!avTrustStore.targets.length" class="muted av-trust-empty">
            数据主目录还未创建。
          </p>
        </div>
        <div class="btn-row av-trust-actions">
          <el-tooltip placement="bottom-start" :show-after="80" :disabled="!avAddDisabled || !avAddHint" :content="avAddHint">
            <span :tabindex="avAddDisabled && avAddHint ? 0 : undefined">
              <el-button
                size="small"
                :loading="isLoading('defenderExclusion')"
                :disabled="avAddDisabled"
                @click="setAvExclusion(true)"
              >
                加入排除项
              </el-button>
            </span>
          </el-tooltip>
          <el-tooltip placement="bottom-start" :show-after="80" :disabled="!avRemoveDisabled || !avRemoveHint" :content="avRemoveHint">
            <span :tabindex="avRemoveDisabled && avRemoveHint ? 0 : undefined">
              <el-button
                size="small"
                :loading="isLoading('defenderExclusion')"
                :disabled="avRemoveDisabled"
                @click="setAvExclusion(false)"
              >
                移除排除项
              </el-button>
            </span>
          </el-tooltip>
        </div>
      </div>
      <div class="av-trust-notes">
        <!-- 代价必须常驻可见，不收进 tooltip：整个主目录（含会话与凭据）不再被实时扫描，
             这是用户拿速度换来的东西，藏在悬停里等于没说过。 -->
        <p class="muted av-trust-note">
          排除后，整个数据主目录（含会话、凭据、设置）不再被 Defender 实时扫描；其中的文件被篡改也不会当场发现。
        </p>
        <p class="muted av-trust-note">
          只对 Microsoft Defender 生效；360 等第三方杀软不受影响，需要在各自的信任区里手动添加。
        </p>
      </div>
    </div>

      <GlobalAgentsCard />

      <!-- 非 Windows：左栏补位（见上方布局注释）。 -->
      <EnvironmentDiagnosticsCard v-if="!isWindowsPlatform" />

      </div>

      <div class="page-layout__col">
    <div class="card">
      <h2>
        <span class="card-title-icon" aria-hidden="true"><el-icon><Brush /></el-icon></span>
        外观
      </h2>
      <div class="appearance-options" role="group" aria-label="外观模式">
        <button v-for="option in themeOptions" :key="option.value" type="button" :aria-pressed="theme === option.value" @click="setTheme(option.value)">
          <component :is="themeIcons[option.value]" :size="22" />
          <span>{{ option.label }}</span>
        </button>
      </div>
      <div v-if="isWindowsPlatform" class="windows-rendering-option">
        <div>
          <div>{{ WINDOWS_RENDERING_LABEL }}</div>
          <p>提升管理界面的小字清晰度，不影响工作台和会话内容。</p>
        </div>
        <el-switch
          :model-value="windowsTextRendering"
          :aria-label="WINDOWS_RENDERING_LABEL"
          @change="setWindowsTextRendering"
        />
      </div>
      <div v-if="isWindowsPlatform" class="windows-rendering-option">
        <div>
          <div>{{ GRAYSCALE_AA_LABEL }}</div>
          <p>影响 Dsh-Xlink 应用内全部页面的文字（含工作台与官网网页版）：更中性、可能更软，OLED / 高 DPI 可试。{{ GRAYSCALE_AA_RESTART_HINT }}</p>
        </div>
        <el-switch
          :model-value="grayscaleAntialiasing"
          :aria-label="GRAYSCALE_AA_LABEL"
          :loading="isLoading('grayscaleAntialiasing')"
          @change="onToggleGrayscaleAntialiasing"
        />
      </div>
    </div>
    <div class="card">
      <h2 class="card-title-with-tip">
        <span class="card-title-icon" aria-hidden="true"><el-icon><Bell /></el-icon></span>
        任务通知
        <el-tooltip placement="bottom-start" :show-after="80">
          <template #content>
            <div class="card-info-tooltip">
              DeepSeek 与 MiniMax 工作台任务完成时都会通知，下方列表会标出来源。
            </div>
          </template>
          <el-icon class="card-info-icon" tabindex="0" role="note" aria-label="任务通知说明"><InfoFilled /></el-icon>
        </el-tooltip>
      </h2>
      <el-form class="notify-form" label-width="152px" label-position="left">
        <el-form-item label="任务完成后通知我">
          <el-switch
            :model-value="notificationStore.enabled"
            :loading="isLoading('notificationSave')"
            @change="(value) => saveNotificationSettings({ enabled: value })"
          />
        </el-form-item>
        <el-form-item label="工作台不在前台才通知">
          <div class="notify-inline">
            <el-switch
              :model-value="notificationStore.notifyAwayOnly"
              :disabled="!notificationStore.enabled"
              :loading="isLoading('notificationSave')"
              @change="(value) => saveNotificationSettings({ notifyAwayOnly: value })"
            />
            <span class="muted">切走或窗口被遮挡时才提醒</span>
          </div>
        </el-form-item>
        <el-form-item label="通知声音">
          <div class="notify-inline">
            <el-switch
              :model-value="notificationStore.sound"
              :disabled="!notificationStore.enabled"
              :loading="isLoading('notificationSave')"
              @change="(value) => saveNotificationSettings({ sound: value })"
            />
            <!-- 声音关着时不试听——否则开关与听到的结果自相矛盾。 -->
            <el-button
              text
              size="small"
              :icon="Headset"
              :loading="isLoading('notificationSoundTest')"
              :disabled="!notificationStore.enabled || !notificationStore.sound || globalBusy"
              @click="testNotificationSound()"
            >
              试听
            </el-button>
          </div>
        </el-form-item>
      </el-form>
      <div class="btn-row">
        <template v-if="notificationStore.unread > 0">
          <span class="notify-unread">{{ notificationStore.unread }} 条未读</span>
          <el-button text size="small" :loading="isLoading('notificationMarkRead')"
            :disabled="globalBusy" @click="markNotificationsRead()">
            全部已读
          </el-button>
        </template>
        <template v-if="isDevBuild">
          <el-button type="primary" size="small" :icon="Bell" :loading="isLoading('notificationTest')"
            :disabled="globalBusy" @click="onTestNotification">
            模拟一次任务完成
          </el-button>
          <span class="muted notify-test-hint">dev 专用。</span>
        </template>
      </div>
      <p v-if="testNote" class="muted notify-hint">{{ testNote }}</p>
      <p v-if="!notificationStore.watching" class="muted notify-hint">
        DeepSeek 工作台未启动或连接已断开，暂无法接收任务完成提醒。
      </p>
      <p
        v-if="mcodeExperience && mcode.view?.running && !notificationStore.watchingMcode"
        class="muted notify-hint"
      >
        MiniMax 工作台连接已断开，暂无法接收任务完成提醒<template v-if="notificationStore.mcodeError">（{{ notificationStore.mcodeError }}）</template>。
      </p>
      <p v-if="notificationStore.notificationsBlocked && notificationStore.environmentNote" class="muted notify-hint">
        {{ notificationStore.environmentNote }}
      </p>
      <el-alert
        v-if="notificationStore.lastError"
        :title="notificationStore.lastError"
        type="warning"
        :closable="false"
        show-icon
      />

      <!-- 最近完成记录：每条带完成时刻与最近一轮对话（提问 + 回复预览）。
           系统通知气泡里是同一段文案；这里让用户回来也能翻到。 -->
      <ul v-if="notificationStore.items.length" class="notify-items">
        <li
          v-for="item in notificationStore.items"
          :key="item.sessionId + '-' + item.finishedAtMs"
          class="notify-item"
        >
          <div class="notify-item-head">
            <span v-if="item.kernel === 'mcode'" class="origin-chip origin-chip-kernel"><span class="minimax-wordmark">MiniMax</span></span>
            <span v-else class="origin-chip origin-chip-kernel">DSH</span>
            <span class="notify-item-title" :title="item.cwd">{{ item.title }}</span>
            <span class="notify-item-time">
              {{ formatNotifyTime(item.finishedAtMs) || '时间未知'
                }}<template v-if="formatNotifyDuration(item.durationMs)">
                · 用时 {{ formatNotifyDuration(item.durationMs) }}</template>
            </span>
          </div>
          <p v-if="item.lastPrompt" class="notify-item-line" :title="item.lastPrompt">
            <span class="notify-item-role">问</span>{{ item.lastPrompt }}
          </p>
          <p v-if="item.lastResponse" class="notify-item-line" :title="item.lastResponse">
            <span class="notify-item-role">答</span>{{ item.lastResponse }}
          </p>
        </li>
      </ul>
      <p v-else class="muted notify-hint">
        暂无已完成任务，任务完成后会在此显示摘要与时间。
      </p>
    </div>

    <div class="card">
      <h2 class="card-title-with-tip">
        <span class="card-title-icon" aria-hidden="true"><SparklesIcon :size="16" /></span>
        更新与提醒
      </h2>
      <div class="settings-pref-row">
        <div class="settings-pref-text">
          <div class="settings-pref-name">更新通道</div>
          <p>测试版提前提供新功能，稳定性可能不及稳定版。由测试版切换到稳定版后，需等到稳定版的版本号高于当前版本时才会更新。</p>
        </div>
        <el-select
          :model-value="updateChannel"
          :loading="isLoading('updateChannel')"
          :disabled="globalBusy"
          aria-label="更新通道"
          class="settings-channel-select"
          @change="onUpdateChannelChange"
        >
          <el-option label="稳定版" value="stable" />
          <el-option label="测试版" value="test" />
        </el-select>
      </div>
      <div class="settings-pref-row">
        <div class="settings-pref-text">
          <div class="settings-pref-name">支持 / 点赞提醒（GitHub Star）</div>
          <p>启动或回到窗口前台时提醒，每天最多一次；有内嵌会话时，等切离或弹出会话后再提醒。</p>
        </div>
        <el-switch
          :model-value="starReminderOn"
          aria-label="Star 提醒"
          @change="setStarReminderEnabled"
        />
      </div>
    </div>

      <!-- Windows：Defender 卡占左栏第三张，这张卡留右栏末尾（见上方布局注释）。 -->
      <EnvironmentDiagnosticsCard v-if="isWindowsPlatform" />

      </div>
    </div>
  </section>
</template>

<style scoped>
.appearance-options { display: flex; gap: 8px; }
.windows-rendering-option {
  display: flex;
  justify-content: space-between;
  align-items: start;
  gap: 12px;
  margin-top: 12px;
  padding-top: 12px;
  border-top: 1px solid var(--border-soft);
}
.windows-rendering-option > div > div:first-child { font-weight: 500; }
.windows-rendering-option p { margin: 4px 0 0; color: var(--text-secondary); font-size: var(--fs-4); }
.appearance-options button {
  flex: 1; display: grid; justify-items: center; gap: 8px; min-height: 76px; padding: 14px 0;
  border: 1px solid var(--border); border-radius: var(--radius-control); background: transparent;
  color: var(--text); cursor: pointer;
  transition: border-color 150ms ease, background-color 150ms ease, box-shadow 150ms ease, color 150ms ease;
}
.appearance-options button[aria-pressed='true'] {
  background: var(--accent-soft);
  border-color: var(--accent);
  color: var(--accent);
  font-weight: 600;
  box-shadow: inset 0 -2px 0 var(--accent), var(--shadow-card);
}
.appearance-options button:hover { background: var(--overlay-faint); }
@media (prefers-reduced-motion: reduce) {
  .appearance-options button { transition: none; }
}

/* 更新通道 / Star 提醒：左侧名称与说明，右侧控件。说明常驻可见——
   切换通道的等待语义和提醒频率都是用户做选择前要先读到的事。 */
.settings-pref-row {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
}
.settings-pref-row + .settings-pref-row { margin-top: 14px; padding-top: 14px; border-top: 1px solid var(--border-soft); }
.settings-pref-name { font-size: var(--fs-5); font-weight: 500; }
.settings-pref-text p {
  margin: 4px 0 0;
  color: var(--text-secondary);
  font-size: var(--fs-4);
  line-height: 1.5;
}
.settings-channel-select { flex: none; width: 108px; }

/* 任务通知列表：来源 chip 是标题前的固定宽项，标题吃掉剩余宽度再省略——
   行头原来是「标题 | 时间」两栏的 space-between，多一个 chip 不加这条标题会
   被挤到中间。 */
.notify-item-head .origin-chip { flex: none; }
.notify-item-head .notify-item-title { flex: 1 1 auto; }

/* 体验开关：名称 / 实验 chip / ⓘ 在左，状态词与开关在右。与端口分组共用
   表单的 12px 行距，不另起一张卡。 */
.settings-experience {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 8px 12px;
  border-radius: var(--radius-control);
  background: var(--surface-sunken);
  border: 1px solid var(--border-soft);
}
.settings-experience__name { display: inline-flex; align-items: center; gap: 8px; font-size: var(--fs-5); }
.settings-experience__action { display: inline-flex; align-items: center; gap: 8px; }
/* Gemini 分组与端口分组同款边框，颜色用 Gemini 品牌蓝，不沿用实验粉。 */
.settings-acp-group { border-color: var(--brand-gemini); }
.settings-acp-group legend { display: inline-flex; align-items: center; gap: 8px; }
/* 「实验」chip 复用来源 chip 的形状，颜色换成实验档（与端口分组的粉色同一语义）。 */
.settings-experience-chip {
  padding: 1px 6px;
  font-size: var(--fs-3);
  line-height: 1.5;
  text-transform: none;
  color: var(--experimental);
  background: var(--experimental-fill);
  border-color: var(--experimental);
}

/* 原生分组为读屏提供内核归属；粉色只标记实验端口，不圈入共用保存按钮。 */
.settings-ports-form { display: grid; gap: 12px; container-type: inline-size; }
.settings-port-actions :deep(.el-form-item__content) { justify-content: flex-end; }
.settings-port-group {
  min-inline-size: 0;
  margin: 0;
  padding: 10px 12px 12px;
  border: 1px solid var(--border);
  border-radius: var(--radius-card);
  background: var(--surface-sunken);
}
.settings-port-group legend {
  padding: 0 6px;
  color: var(--text-secondary);
  font-size: var(--fs-5);
  font-weight: 600;
}
.settings-port-kind { margin-left: 6px; font-size: var(--fs-3); font-weight: 500; }
/* MiniMax 的实验标识只染图例与 chip，边框跟其他分组一样用默认色。 */
.settings-port-group--experimental legend { color: var(--experimental); }
.settings-port-group--experimental .settings-port-kind {
  padding: 2px 6px;
  background: var(--experimental-fill);
  border-radius: var(--radius-control);
}

/* 窄栏改为上下排列，避免长标签挤压五位端口号和步进按钮。 */
@container (max-width: 310px) {
  .settings-port-group :deep(.el-form-item) { flex-direction: column; align-items: flex-start; }
  .settings-port-group :deep(.el-form-item__content) { width: 100%; }
}

/* MiniMax 两个端口各占一行：卡片里 form-item 的默认下距已清零，补回行距。 */
.settings-form .el-form-item + .el-form-item { margin-top: 8px; }

/* Defender 卡：状态 / 目录 / 动作 / 说明四段。路径走三列栅格——标签与状态列按
   内容取宽，中间的长路径在自己的列里折行，不会把「加入 / 移除」挤到下一行。
   字号自己写：`.muted` 只管颜色（全仓 23 处在用），往里加字号会连带改掉六个面板。 */
.av-trust-body { display: flex; flex-direction: column; gap: 8px; }
.av-trust-state { margin: 0; color: var(--text-secondary); font-size: var(--fs-5); line-height: 1.5; }
.av-trust-paths {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 8px 10px;
  border-radius: var(--radius-control);
  background: var(--surface-sunken);
  border: 1px solid var(--border-soft);
}
.av-trust-path {
  display: grid;
  grid-template-columns: 64px minmax(0, 1fr) auto;
  align-items: baseline;
  gap: 8px;
  font-size: var(--fs-5);
  line-height: 1.5;
}
.av-trust-path__label { color: var(--text-muted); }
.av-trust-path__value { color: var(--text-secondary); font-family: var(--font-mono); font-size: var(--fs-3); overflow-wrap: anywhere; }
.av-trust-path__state {
  padding: 0 7px;
  border-radius: 999px;
  background: var(--surface);
  color: var(--text-muted);
  font-size: var(--fs-2);
  white-space: nowrap;
}
.av-trust-empty { margin: 0; font-size: var(--fs-5); }
.av-trust-actions { margin-top: 2px; }
.av-trust-notes { display: flex; flex-direction: column; gap: 4px; }
.av-trust-note { margin: 0; font-size: var(--fs-5); line-height: 1.5; }
</style>
