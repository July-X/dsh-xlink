// 日志查看面板的状态与动作：<data_dir>/logs/ 下每个 *.log 一个侧签，
// 打开时读最新文件（按文件名排序，kernel.log 是实时输出），切签按需读取，
// 「刷新」重读当前签。
import { reactive } from 'vue';
import { invoke } from '../shell/bridge.js';
import { toastActionError, toastError } from '../shell/notify.js';
import { withLoading } from '../shell/loading.js';
import { stripAnsi } from '../shell/progress.js';

export const logModal = reactive({
  visible: false,
  files: [],
  activeName: null,
  content: '',
  // 正在读取的文件名（读一个签时只有那个签显示加载态）。旧实现是一个全局
  // boolean，切签或刷新时整块面板都在转圈，且 `withLoading` 对同一个 key
  // 的重入直接忽略 —— 大日志还没读完时再点「刷新」什么都不发生（P2-38）。
  loadingName: null,
  /**
   * 打开时点名要看的那份证据（完整路径或文件名，空串 = 没点名）。
   *
   * **与 `activeName` 分开存**：后者是「当前正在显示哪个签」，每切一次签就
   * 变；前者是「这次打开是谁要的」，在整个弹层生命周期里不变。混成一个字段
   * 的话，用户手动切到别的签之后一次刷新就会被拽回证据文件。
   */
  askedEvidence: '',
  /** 点名的证据没找到时的原路径，用于说清「是哪一份不见了」。 */
  missingEvidence: '',
  /**
   * 日志**清单**的读取状态：`unloaded` / `loading` / `ready` / `failed`。
   *
   * 它存在是因为 `files` 空着手法上分不清两种完全不同的情况（审查 R2-P2-03）：
   * 「确实没有日志」和「压根还没读过」。概览控制塔拿 `files.length` 直接显示
   * 「暂无」，而那份列表过去只有 `showLogs()` 之后才被填——于是用户第一次
   * 打开概览看到的是「暂无」，哪怕机器上有二十份日志、只是他还没打开过弹层。
   * 把这三种状态分开，「暂无」才是一个可以说出口的结论。
   */
  listState: 'unloaded',
  /** `listState === 'failed'` 时的原因，用于显示重试入口。 */
  listError: '',
});

/// 日志文件按用途分类；侧栏按此顺序自上而下渲染。`id` 是文件名 `name` 段
/// 的判据，详见 [`categorizeLogFile`]。
export const LOG_CATEGORIES = [
  { id: 'kernel', label: '工作台运行' },
  { id: 'install', label: '工作台安装' },
  { id: 'plugin-wiring', label: '插件配置' },
  { id: 'plugin', label: '插件安装' },
  { id: 'pnpm-install', label: 'pnpm 安装' },
  { id: 'node-install', label: 'Node 安装' },
  { id: 'update-cleanup', label: '更新清理' },
  { id: 'other', label: '其他日志' },
];

// 已知内核族（与 `src-tauri/src/pkg/registry.rs::KERNEL_FAMILY_*` 对齐），
// 用这份白名单区分实例感知格式与壳级格式，避免按 `-` 段数判定时把
// `release-install-0.1.2-rc.6-...` 这种 name 自带 `-` 的壳级日志误归类。
const KNOWN_FAMILIES = new Set(['dsh', 'mcode']);

// 文件名格式（定义在 `src-tauri/src/shell/process.rs::log_file_name`）：
// - 壳级：`<kind>-<name>-<date>.log`（name 可含 `-`）
// - 实例感知：`<kind>-<family>-<instance_id>-<name>-<date>.log`
// 同时支持旧轮转备份 `<base>.log.<n>` 与新轮转备份 `<base>.<n>.log` 两种命名。
export function parseLogFilename(filename) {
  let stem = filename.replace(/\.log(?:\.\d+)?$/i, '');
  const genMatch = stem.match(/\.(\d+)$/);
  if (genMatch) stem = stem.slice(0, -genMatch[0].length);
  const parts = stem.split('-');
  if (parts.length < 4) return { name: stem };
  // 最后 3 段必须形如 `YYYY-MM-DD`，否则整体回退
  const [year, month, day] = parts.slice(-3);
  if (!/^\d{4}$/.test(year) || !/^\d{2}$/.test(month) || !/^\d{2}$/.test(day)) {
    return { name: stem };
  }
  const middle = parts.slice(0, -3);
  if (middle[1] === 'mcode') {
    // MiniMax 实例 ID 自带 mcode- 前缀，且短 ID 可能包含连字符。
    const instance = middle.slice(2).join('-').match(/^mcode-(?:[A-Za-z0-9_-]{22}|[a-f0-9]{32})-(.+)$/);
    return { name: instance ? instance[1] : middle.slice(1).join('-') };
  }
  if (middle[1] === 'dsh') {
    // 实例 id 可以带连字符，例如默认开发实例 default-dev。
    const instance = middle.slice(2).join('-').match(/^(.+)-(kernel|install-.+)$/);
    if (instance) return { name: instance[2] };
  }
  // middle[0] = kind；实例感知格式 middle[1] 是已知内核族
  if (middle.length >= 3 && KNOWN_FAMILIES.has(middle[1])) {
    return { name: middle.slice(3).join('-') };
  }
  return { name: middle.slice(1).join('-') };
}

// 文件名不能完整表示所有历史日志的归属；不确定时不从任一筛选中排除。
export function logFileSource(filename) {
  const match = String(filename || '').match(/^(?:dev|release)-(.+)-\d{4}-\d{2}-\d{2}(?:\.\d+)?\.log(?:\.\d+)?$/);
  if (!match) return 'unknown';
  const body = match[1];
  if (/^mcode-(?:install|ponytail|memory|lifecycle)$/.test(body) ||
      /^mcode-mcode-(?:[A-Za-z0-9_-]{22}|[a-f0-9]{32})-(?:kernel|install-.+)$/.test(body)) return 'mcode';
  if (/^dsh-[A-Za-z0-9_.-]*-(?:kernel|install-.+)$/.test(body)) return 'dsh';
  if (/^(?:node-install|pnpm-install-\d+|shell-update-cleanup|plugin-.+)$/.test(body)) return 'shared';
  return 'unknown';
}

export function filterLogFiles(files, source, pinnedName = '') {
  if (!['dsh', 'mcode', 'shared'].includes(source)) return files || [];
  return (files || []).filter(file => {
    if (file.name === pinnedName) return true;
    const owner = logFileSource(file.name);
    return owner === 'unknown' || owner === 'shared' || owner === source;
  });
}

const LOG_SOURCE_BADGES = {
  dsh: 'DeepSeek',
  mcode: 'MiniMax',
  shared: '公共',
};

// 将长文件名格式化为易读的侧栏条目：{ title, meta, badge, source }。
// 原始文件名保留在 :title / tooltip，不丢失排查信息。
export function formatLogEntry(filename) {
  const raw = String(filename || '');
  const dateMatch = raw.match(/-(\d{4}-\d{2}-\d{2})(?:\.(\d+))?\.log(?:\.(\d+))?$/i);
  if (!dateMatch) {
    return { title: raw, meta: '', badge: '', source: 'unknown' };
  }
  const date = dateMatch[1];
  const shortDate = date.slice(5);
  const gen = dateMatch[2] || dateMatch[3] || '';
  const genSuffix = gen ? ` #${gen}` : '';
  const dateWithGen = `${date}${genSuffix}`;
  const shortWithGen = `${shortDate}${genSuffix}`;
  const logical = parseLogFilename(raw).name;
  const source = logFileSource(raw);
  const badge = LOG_SOURCE_BADGES[source] || '';

  if (logical === 'kernel') {
    return { title: dateWithGen, meta: '', badge, source };
  }
  if (logical.startsWith('install-')) {
    return { title: logical.slice('install-'.length), meta: shortWithGen, badge, source };
  }
  if (logical === 'mcode-install') {
    return { title: 'MiniMax 安装', meta: shortWithGen, badge, source };
  }
  if (logical === 'mcode-ponytail') {
    return { title: 'Ponytail', meta: shortWithGen, badge, source };
  }
  if (logical === 'mcode-memory') {
    return { title: '记忆模块', meta: shortWithGen, badge, source };
  }
  if (logical === 'mcode-lifecycle') {
    return { title: '生命周期', meta: shortWithGen, badge, source };
  }
  if (logical === 'plugin-wiring') {
    return { title: date, meta: gen ? `#${gen}` : '', badge, source };
  }
  if (logical.startsWith('plugin-')) {
    return { title: logical.slice('plugin-'.length), meta: shortWithGen, badge, source };
  }
  if (logical.startsWith('pnpm-install-') || logical === 'node-install' || logical === 'shell-update-cleanup') {
    return { title: dateWithGen, meta: '', badge, source };
  }
  return { title: dateWithGen, meta: logical, badge, source };
}

export function selectedLogForSource(files, source, activeName, pinnedName = '') {
  const visible = filterLogFiles(files, source, pinnedName);
  return visible.some(file => file.name === activeName) ? activeName : visible[0]?.name || '';
}

// 把日志文件名分到 [`LOG_CATEGORIES`] 中的一类。判据只看 `name` 段。
export function categorizeLogFile(filename) {
  const { name } = parseLogFilename(filename);
  if (name === 'kernel') return 'kernel';
  if (name.startsWith('install-') || name === 'mcode-install') return 'install';
  if (name === 'plugin-wiring' || name === 'mcode-ponytail' || name === 'mcode-memory') return 'plugin-wiring';
  // 必须在 plugin-wiring 之后，否则会被这条通吃
  if (name.startsWith('plugin-')) return 'plugin';
  if (name.startsWith('pnpm-install-')) return 'pnpm-install';
  if (name === 'node-install') return 'node-install';
  if (name === 'shell-update-cleanup') return 'update-cleanup';
  return 'other';
}

// 把平铺的文件列表按 [`LOG_CATEGORIES`] 的顺序分组，组内保留原顺序
// （list_log_files 已按「基名逆序 + 代次升序」排好）。空类不渲染。
export function groupLogFiles(files) {
  const buckets = new Map();
  for (const category of LOG_CATEGORIES) buckets.set(category.id, []);
  for (const file of files || []) {
    buckets.get(categorizeLogFile(file.name)).push(file);
  }
  return LOG_CATEGORIES
    .map((category) => ({ ...category, files: buckets.get(category.id) }))
    .filter((group) => group.files.length > 0);
}

// 请求序号：只有最后一次发起的读取可以落内容，避免慢的旧响应盖掉新结果。
let logReadSeq = 0;

export function formatLogSize(bytes) {
  if (bytes < 1024) return bytes + ' B';
  if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(1) + ' KB';
  return (bytes / (1024 * 1024)).toFixed(2) + ' MB';
}

// 日志展示的统一口径：磁盘保留 pnpm/tsdown 的原始终端输出（含 ANSI 颜色码），
// 展示前一律剥离；空文件给一句人话而不是空白。日志面板、全屏日志窗口与进度
// 浮层的实时流共用这一条，别再各写一遍 `stripAnsi(text || '') || '（暂无内容）'`。
export function displayLogText(text) {
  return stripAnsi(text || '') || '（暂无内容）';
}

export function loadActiveLog() {
  if (!logModal.activeName) {
    logReadSeq += 1;
    logModal.loadingName = null;
    logModal.content = '（暂无日志）';
    return Promise.resolve();
  }
  const target = logModal.activeName;
  const seq = ++logReadSeq;
  logModal.content = '读取中…';
  logModal.loadingName = target;
  // 标题栏脉冲：把**真实读取**包进 withLoading，key 带序号——同一个 key 的
  // 重入会被 withLoading 直接忽略，带序号才能让「读大日志时再点刷新」照常
  // 发起。此前用空壳 Promise 假装脉冲，下一微任务就结束，读取期间根本不亮。
  const pulse = withLoading(`logReadPulse:${seq}`, () =>
    invoke('read_log_file', { name: target })
  );
  return pulse
    .then((text) => {
      // 读取期间用户可能已切签，或有更新的请求在飞：只有最新一次落内容。
      if (seq !== logReadSeq || logModal.activeName !== target) return;
      logModal.content = displayLogText(text);
    })
    .catch((e) => {
      if (seq !== logReadSeq) return;
      logModal.content = '读取失败：' + e + '。可点击「刷新」重试，或在概览页打开数据目录查看 logs 文件夹。';
    })
    .finally(() => {
      if (seq === logReadSeq) logModal.loadingName = null;
    });
}

export function switchLogTab(name) {
  if (name === logModal.activeName) {
    return loadActiveLog();
  }
  logModal.activeName = name;
  // 用户自己选了签，「证据已清理」那条提示就此作废——它描述的是刚才那次
  // 打开时的状态，继续挂着会让人以为现在显示的这份也是找不到的那份。
  logModal.missingEvidence = '';
  return loadActiveLog();
}

// 重新列文件，让新安装日志与轮转后的 kernel.log 出现；当前签还在就留在
// 原签，否则退回第一个签（或空态）。
export function refreshLogTabs() {
  logModal.listState = 'loading';
  return invoke('list_log_files')
    .then((files) => {
      logModal.files = files || [];
      logModal.listState = 'ready';
      logModal.listError = '';
      const names = logModal.files.map((f) => f.name);
      const keep = logModal.activeName && names.includes(logModal.activeName) ? logModal.activeName : null;
      if (keep) {
        logModal.activeName = keep;
        return loadActiveLog();
      }
      // 打开时点名了某一份证据（诊断层的「查看日志」会带上路径）：定位到它，
      // **而不是**退回第一个签。见 [`resolvePreferred`]。
      const preferred = resolvePreferred(names);
      logModal.preferredName = null;
      if (preferred === 'missing') {
        logModal.missingEvidence = logModal.askedEvidence || '';
        logModal.activeName = null;
        logModal.content = `本次诊断关联的日志文件已不在 logs 目录中（${logModal.missingEvidence}），可能已被自动轮转清理。点击左侧任意日志即可查看现存文件。`;
        return null;
      }
      logModal.missingEvidence = '';
      logModal.activeName = preferred || names[0] || null;
      if (logModal.activeName) {
        return loadActiveLog();
      }
      logModal.content = '（暂无日志文件）';
      return null;
    })
    .catch((e) => {
      logModal.listState = 'failed';
      logModal.listError = String(e);
      return toastActionError('读取日志列表失败', e, '请点击「刷新」重试，或在概览页打开数据目录查看 logs 文件夹', 4000);
    });
}

/**
 * 只读清单，**不打开弹层、不定位任何一份文件**（审查 R2-P2-03）。
 *
 * 概览控制塔的「系统健康」要显示日志份数，但它是随手看的页面，不该为了一个
 * 读数去把整个弹层拉起来——而 `showLogs()` 会顺带定位到第一个签并把内容读进
 * 内存，代价与这一行读数完全不成比例。静默版只发一次 `list_log_files`。
 *
 * 失败不弹 toast：这一行会自己显示失败与重试，概览又是最不该在用户没动作时
 * 弹提示的地方（动作发起的失败才出声，见 `refreshLogTabs`）。
 *
 * 在途去重：**已有请求在飞就加入它，而不是再发一次**。控制塔挂载与弹层刷新
 * 可能同时要这份清单，而在飞的那次刚发出去、拿到的就是最新数据——重复发一次
 * 只是多一次 IPC。用户点「重试」同样走这里：上一次失败时在途标记已经被
 * 清掉，所以它会真的重发。
 */
let logListInFlight = null;
export function loadLogList() {
  if (logListInFlight) return logListInFlight;
  logModal.listState = 'loading';
  const task = invoke('list_log_files')
    .then((files) => {
      logModal.files = files || [];
      logModal.listState = 'ready';
      logModal.listError = '';
      return logModal.files;
    })
    .catch((e) => {
      logModal.listState = 'failed';
      logModal.listError = String(e);
      return null;
    })
    .finally(() => {
      if (logListInFlight === task) logListInFlight = null;
    });
  logListInFlight = task;
  return task;
}

/**
 * 打开时点名的那份证据，在现有文件里能不能找到。
 *
 * **只按文件名（basename）匹配，且只在 `list_log_files` 返回的集合里选**：
 * 前端绝不把任意路径原样交给 `read_log_file`——那等于让调用方去读
 * logs/ 之外的任意文件。传入的是完整路径还是文件名都吃，取最后一段。
 *
 * 返回文件名 / `null`（没点名，按普通流程走）/ `'missing'`（点名了但找不到）。
 * `'missing'` 单列一个取值而不是复用 `null`：「没点名」与「点名了但已被清理」
 * 在界面上的处置完全不同，后者必须说清而不是静默退回第一份。
 */
export function resolvePreferred(names) {
  const asked = String(logModal.askedEvidence || '');
  if (!asked) return null;
  const base = asked.split(/[\\/]/).pop() || '';
  if (!base) return 'missing';
  return (names || []).includes(base) ? base : 'missing';
}

export function showLogs(preferredEvidencePath) {
  logModal.visible = true;
  logModal.activeName = null;
  logModal.missingEvidence = '';
  // 存的是**完整路径**（诊断记录里的证据就是这样），匹配时才取 basename。
  logModal.askedEvidence = String(preferredEvidencePath || '');
  refreshLogTabs();
}

export function hideLogs() {
  logModal.visible = false;
  logModal.askedEvidence = '';
  logModal.missingEvidence = '';
}

/**
 * 打开独立日志阅读窗口（后端 `open_log_window`）。
 *
 * **放在共享层而不是某个组件里**：概览「系统健康 → 日志系统」的「查看」与
 * 日志弹层的「全屏」是同一件事的两个入口，必须走同一段实现。两个入口各写
 * 一份的后果不是重复劳动，是迟早一个改了另一个没改，于是又回到「同一屏两个
 * 日志入口、点开结果不一致」那个已经被用户点掉一次的状态。
 *
 * `name` 可以为空：概览那一格手里只有份数，没有「当前签」。空名开出来的是
 * `index.html?log=`，查看器据此走自己的兜底（先 `kernel` 分组，再任意第一份）。
 * 非空名后端照旧校验，不放宽。
 */
export function openLogWindow(name) {
  return withLoading('openLogWindow', () =>
    invoke('open_log_window', { name: String(name || '') }).catch((e) => {
      // 后端已经给出「下一步」文案，优先原样展示。
      toastError((e && e.message) || '打开日志窗口失败：' + e);
    })
  );
}

/// 侧栏宽度持久化（localStorage）——主面板弹窗与独立全屏窗口共用，逻辑一致
/// 不应该各自实现一份。`globalThis.localStorage` 而不是裸 `localStorage`：
/// 浏览器里都解析得到，但单元测试在 Node 里跑，裸引用会抛 ReferenceError
/// 被 try/catch 吞掉，从而把所有调用都退化到默认值。`globalThis` 也允许
/// 测试用一个内存版的 stub 替换它。localStorage 可能被禁用（隐私模式 /
/// 磁盘满），读取与写入都吞异常，落到默认值不阻塞 UI。
const SIDEBAR_WIDTH_DEFAULTS = {
  modal: { default: 220, min: 180, max: 420 },
  window: { default: 240, min: 180, max: 560 },
};

export function loadSidebarWidth(storageKey, variant) {
  const range = SIDEBAR_WIDTH_DEFAULTS[variant] || SIDEBAR_WIDTH_DEFAULTS.modal;
  try {
    const ls = globalThis.localStorage;
    if (!ls) return range.default;
    const raw = ls.getItem(storageKey);
    if (!raw) return range.default;
    const parsed = parseInt(raw, 10);
    if (!Number.isFinite(parsed)) return range.default;
    return Math.max(range.min, Math.min(range.max, parsed));
  } catch {
    return range.default;
  }
}

export function saveSidebarWidth(storageKey, next) {
  try {
    const ls = globalThis.localStorage;
    if (!ls) return;
    ls.setItem(storageKey, String(next));
  } catch {
    // 吞掉：localStorage 不可用不该让 UI 报错
  }
}

/**
 * 侧栏分组的折叠状态：`Set<分组 id>`（[`LOG_CATEGORIES`] 的 id 之一）。
 *
 * **放在共享层而不是 LogSidebar 内部**：弹层与独立窗口是两个宿主，而「收起
 * 这一类」是用户对整个日志列表的意图——在一个宿主里收起、切到另一个又全展
 * 开，读起来就是这个开关没记住。落点与侧栏宽度同一条纪律（见下方
 * [`loadSidebarWidth`]），但键是**共用**的：宽度是每个宿主的排版偏好（弹层
 * 窄、独立窗口宽），折叠不是。
 *
 * 只记**收起**的组，不记展开的：日后新增一类日志时它默认是展开的，这才是
 * 稳妥的一侧。反过来记「展开的组」，新分类在用户那儿默认收着，而开关藏在
 * 标题上——他未必知道要去点。
 */
export const collapsedLogGroups = reactive(new Set());

const COLLAPSED_GROUPS_KEY = 'dsh.logs.collapsedGroups';

/**
 * 读 localStorage 里的折叠集合，**只保留 `LOG_CATEGORIES` 里还活着的 id**：
 * 分类改名或删掉之后，留在集合里的那个 id 既没有渲染方，又会让「这个组是
 * 收着的吗」永远为真。值不是 JSON / 不是字符串数组 / localStorage 不可用
 * （隐私模式、磁盘满）一律当作「一组都没收起」——同 `loadSidebarWidth`。
 */
export function readCollapsedLogGroups() {
  try {
    const raw = globalThis.localStorage && globalThis.localStorage.getItem(COLLAPSED_GROUPS_KEY);
    const parsed = raw ? JSON.parse(raw) : [];
    if (!Array.isArray(parsed)) return [];
    const known = new Set(LOG_CATEGORIES.map((c) => c.id));
    return parsed.filter((id) => typeof id === 'string' && known.has(id));
  } catch {
    return [];
  }
}

/// 写回折叠集合。写入失败只让这次折叠不留痕，不影响这一次点击的效果。
export function saveCollapsedLogGroups() {
  try {
    const ls = globalThis.localStorage;
    if (!ls) return;
    ls.setItem(COLLAPSED_GROUPS_KEY, JSON.stringify([...collapsedLogGroups]));
  } catch {
    // 吞掉：localStorage 不可用不该让侧栏点不动
  }
}

/// 点分组标题的动作：收起 ⇄ 展开。
export function toggleLogGroup(id) {
  if (collapsedLogGroups.has(id)) collapsedLogGroups.delete(id);
  else collapsedLogGroups.add(id);
  saveCollapsedLogGroups();
}

/**
 * 展开某一组（激活的文件换了、它落在收起的那一组里时调，见 LogSidebar）。
 *
 * 已经展开就**什么都不做**——包括不写 localStorage：每切一次文件都同步写一
 * 次盘不值得，而且那个键只在折叠状态真变了的时候才需要更新。
 */
export function expandLogGroup(id) {
  if (!collapsedLogGroups.has(id)) return;
  collapsedLogGroups.delete(id);
  saveCollapsedLogGroups();
}

// 启动时把持久化的折叠状态读进内存（两个宿主共用这一份模块状态；独立窗口
// 与弹层各自是一个 webview，各自读一次同一个键，此后不再互相同步——与主题
// 那条广播的取舍相同：折叠不是需要在两个窗口之间实时跟随的状态）。
for (const id of readCollapsedLogGroups()) collapsedLogGroups.add(id);

/// 给一个滚动容器挂「滚动期间才显滚动条」行为：scroll 事件加 `.is-scrolling`，
/// 800ms 内无新滚动则移除（自然淡出）。返回解绑函数（unmount / 容器消失时调）。
/// 与 theme.css 的 `.log-content.is-scrolling` / `.log-tabs.is-scrolling`
/// 配套使用（两者默认 scrollbar-color 透明，滚动期间切到可见色）。
export function bindScrollAutoHide(el) {
  if (!el) return () => {};
  let timer = null;
  const onScroll = () => {
    el.classList.add('is-scrolling');
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => el.classList.remove('is-scrolling'), 800);
  };
  el.addEventListener('scroll', onScroll, { passive: true });
  return () => {
    el.removeEventListener('scroll', onScroll);
    if (timer) clearTimeout(timer);
  };
}

/**
 * 按一份预检报告打开它的证据日志。
 *
 * 预检报告里的 `evidencePath` 才是**这次预检**写到的那份沙盒日志；不传它
 * 就只是打开日志列表的第一份文件（审查 P1-02）。预检通过时该字段为空串，
 * 那时退回无参数的打开方式——没有证据可指，就不要假装有一份。
 */
export function openLogsForReport(report) {
  return showLogs((report && report.evidencePath) || '');
}
