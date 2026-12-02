// 记忆效果页签的共享状态与纯展示函数（P0：只读聚合，不落账）。
//
// 数据全部来自后端 memory_effect_report 命令（字段与口径见
// docs/features/memory/effectiveness-dashboard-design.md §4.3 / §5 与本文件各函数注释）：
// 会话日志只读扫描 + memory.json / jobs.json 聚合。前端只做格式化与展示，
// 不自行汇总或换算率值——例外只有合同没下发的「覆盖率」这一类派生读数，
// 由这里的 sharePercent 计算；分母不足时面板只显示计数（设计 §4.5）。
//
// 缺字段一律显示「—」而不是 0：「0」是「真的是零」，「—」是「这个版本没有这个数」，
// 两者在验收时读起来完全不同。
import { reactive } from 'vue';
import { invoke } from '../shell/bridge.js';
import { withLoading } from '../shell/loading.js';
import { formatBytes as formatBytesLabel } from '../shell/labels.js';

/** 时间窗只接受这三档（合同 §3.1；后端对其它值 clamp 到最近合法值）。 */
export const EFFECT_RANGES = [7, 30, 90];

/** 样本量下限：低于这个数只给计数、不给百分比（设计 §4.5 / §5.2）。 */
export const MIN_SAMPLE = 30;

const DASH = '—';

export const effectStore = reactive({
  /** memory_effect_report 的最近一次成功返回；失败时保留上一次。 */
  report: null,
  /** 请求是否在途（页面骨架屏与刷新按钮共用）。 */
  loading: false,
  /** 最近一次失败的文案；成功一次就清空。 */
  error: '',
  /** 当前时间窗（7 / 30 / 90）。 */
  rangeDays: 7,
});

/** 数字能否当读数用：null / undefined / '' / NaN / Infinity 都不算。 */
export function finiteNumber(value) {
  if (value === null || value === undefined || value === '') return null;
  const number = Number(value);
  return Number.isFinite(number) ? number : null;
}

export function isRangeDay(days) {
  return EFFECT_RANGES.indexOf(Number(days)) >= 0;
}

export function formatPercent(value) {
  const number = finiteNumber(value);
  if (number === null) return DASH;
  return number.toFixed(1) + '%';
}

/**
 * 率值统一入口：后端下发的是 0–100 的百分数（合同 §2.2 的 14.4 即 14.4%），
 * 前端不再乘 100（Lead 2026-10-31 裁决）；越界先 clamp 再显示。
 */
export function formatRatio(value) {
  const number = finiteNumber(value);
  if (number === null) return DASH;
  return formatPercent(Math.min(100, Math.max(0, number)));
}

/** 计数：千分位；缺字段回「—」而不是 0。 */
export function formatCount(value) {
  const number = finiteNumber(value);
  if (number === null) return DASH;
  return Math.round(number).toLocaleString('zh-CN');
}

/**
 * token 估算：与用量页 formatTokens 同一套单位口径（B / M / K，两位小数），
 * 但缺字段回「—」——效果页所有 token 都是估算值，不能被读成精确数。
 */
export function formatTokens(value) {
  const number = finiteNumber(value);
  if (number === null) return DASH;
  const abs = Math.abs(number);
  if (abs >= 1e9) return (number / 1e9).toFixed(2) + 'B';
  if (abs >= 1e6) return (number / 1e6).toFixed(2) + 'M';
  if (abs >= 1e3) return (number / 1e3).toFixed(2) + 'K';
  return String(Math.round(number));
}

/** 字节：复用 labels.js 的 1024 进制口径，只补上「缺字段 = —」。 */
export function formatBytes(value) {
  const number = finiteNumber(value);
  if (number === null) return DASH;
  if (number <= 0) return '0 B';
  return formatBytesLabel(number);
}

const DATE_PREFIX = /^(\d{4})-(\d{2})-(\d{2})/;

/** 2026-10-25 → 10-25；认不出时原样返回（空值回「—」）。 */
export function shortDate(value) {
  const text = String(value === null || value === undefined ? '' : value).trim();
  if (!text) return DASH;
  const match = DATE_PREFIX.exec(text);
  return match ? match[2] + '-' + match[3] : text;
}

/**
 * 把一条健康读数归一成 ok / warn / bad / unknown 四档（面板据此上色与写说明）。
 * - 默认「越大越好」：值 >= good 为 ok、>= warn 为 warn、其余 bad。
 * - lowerIsBetter：解码失败数、未知事件占比这类「越小越好」的读数。
 * - 没给阈值或值不是有限数时回 unknown，不猜。
 */
export function healthLevel(value, options) {
  const number = finiteNumber(value);
  if (number === null) return 'unknown';
  const config = options || {};
  const good = finiteNumber(config.good);
  const warn = finiteNumber(config.warn);
  if (good === null && warn === null) return 'unknown';
  if (config.lowerIsBetter === true) {
    if (good !== null && number <= good) return 'ok';
    if (warn !== null && number <= warn) return 'warn';
    return 'bad';
  }
  if (good !== null && number >= good) return 'ok';
  if (warn !== null && number >= warn) return 'warn';
  return 'bad';
}

/**
 * 计数占比 → 0–100 的百分数；分母缺失或为 0 时回 null（面板显示「—」）。
 *
 * 这是唯一由前端派生的读数：合同 §2.2 只下发会话 / 注入计数，没有下发覆盖率字段
 * （设计 §5.2 的读数条要「12 / 48 会话 · 覆盖率 25%」）。公式只看这两个计数：
 * 触达会话 / 活跃会话。
 */
export function sharePercent(part, total) {
  const numerator = finiteNumber(part);
  const denominator = finiteNumber(total);
  if (numerator === null || denominator === null || denominator <= 0) return null;
  return (numerator / denominator) * 100;
}

/** 样本量够不够给百分比（设计：分母 < 30 只给计数，不给比率）。 */
export function sampleEnough(count) {
  const value = finiteNumber(count);
  return value !== null && value >= MIN_SAMPLE;
}

/** 后端错误转一句用户能读的话；命令返回的具体原因优先保留。 */
function effectErrorText(error) {
  if (typeof error === 'string' && error) return error;
  if (error && typeof error.message === 'string' && error.message) return error.message;
  return '读取记忆效果数据失败。';
}

/** 当前窗口有没有可用缓存：只有同窗口的成功报告才算（换档 / 强制刷新必重读）。 */
function canReuseReport() {
  const report = effectStore.report;
  return !!(report && report.range_days === effectStore.rangeDays);
}

/**
 * 读记忆效果报告。
 * - 首次进入 / 时间窗变化才真的发命令；同一窗口再次进入吃缓存（切页签不重扫）。
 * - options.force 是「刷新」：跳过缓存强制重扫。
 * - 失败保留上一次成功数据、只设 error，页面不会因此变空。
 * - 返回值是「这一次能展示的报告」（成功是最新那份，失败是上一次成功的那份）。
 */
export function loadEffectReport(options) {
  const force = !!(options && options.force);
  if (!isRangeDay(effectStore.rangeDays)) effectStore.rangeDays = 7;
  if (!force && canReuseReport()) return Promise.resolve(effectStore.report);
  const rangeDays = effectStore.rangeDays;
  effectStore.loading = true;
  effectStore.error = '';
  let started = false;
  return withLoading('memoryEffect', function () {
    started = true;
    // Tauri 命令参数在 IPC 侧是 camelCase（与 memory_preview_context 的 queryText 同一条约定），
    // 只有返回值是后端 serde 的 snake_case。传错名字不会报错，只会让 range_days 取缺省值。
    return invoke('memory_effect_report', { rangeDays: rangeDays })
      .then(function (report) {
        if (!report || typeof report !== 'object') {
          effectStore.error = '后端没有返回效果数据。';
          return effectStore.report;
        }
        effectStore.report = report;
        return report;
      })
      .catch(function (error) {
        effectStore.error = effectErrorText(error);
        return effectStore.report;
      });
  }).finally(function () {
    // 重入守卫会直接返回 undefined（不会执行 fn）：这时加载态属于前一次请求，
    // 不能替它复位；真正执行过的那次结束时才清。
    if (started) effectStore.loading = false;
  });
}

/**
 * 切时间窗：只接受 7/30/90，其它值原样忽略（不猜也不 clamp，免得点一下跳到意外窗口）；
 * 同一窗口不重复发命令。
 */
export function setEffectRange(days) {
  if (!isRangeDay(days)) return Promise.resolve(effectStore.report);
  const next = Number(days);
  if (next === effectStore.rangeDays && canReuseReport()) return Promise.resolve(effectStore.report);
  const previous = effectStore.rangeDays;
  effectStore.rangeDays = next;
  return loadEffectReport().then(function (report) {
    // 失败 / 被重入守卫吞掉时报告还是上一档：按钮和卡片标签不能停在新窗口，
    // 否则用户会拿 7 天的数字读「近 30 天」。错误本身由 loadEffectReport 设。
    if (!report || report.range_days !== next) effectStore.rangeDays = previous;
    return report;
  });
}

// —— P1：原因映射、账本 / 对比 / 下钻的展示函数 -----------------------------

/** 合同 §1.2 的 reason 枚举 → 中文标签；认不出的原样返回（新原因先看得见，不吞成「未知」）。 */
const REASON_LABELS = {
  turn: '新回合',
  library_change: '库变化',
  probe: '探测',
  disabled: '开关关闭',
  no_hit: '未匹配到记忆',
  // **旧桶**：budget 曾经把「同回合已查过」与「预算真的用完」混成一个桶，
  // 新插件改报两个（already_queried_this_turn / budget_exhausted）。
  // 旧账本里的 budget 行原样显示、**不并进新桶**——并进去等于把旧的混账重新说成「预算触顶」。
  budget: '旧版合并记录（预算或去重）',
  already_queried_this_turn: '同回合已查过',
  budget_exhausted: '预算用尽',
  bridge_failed: '插件连接失败',
  no_change: '内容未变',
  // 账本把「库被清空、正文变成空」也记一次 inject；标出来，避免读成一次真注入。
  cleared: '清空（内容变空）',
  // P2：对照实验的两种「跳过」/分组标签。实验分组事件不是观测口径的 skip，
  // 但它的 reason 仍可能出现在最近事件里，不能原样显示英文。
  experiment_control: '对照实验',
  control: '对照组',
  treatment: '实验组',
};

export function reasonText(reason) {
  if (reason === null || reason === undefined || reason === '') return DASH;
  const text = String(reason);
  return REASON_LABELS[text] || text;
}

/** 账本事件类型：inject / skip。 */
const KIND_LABELS = { inject: '注入', skip: '跳过', experiment: '分组' };

export function kindText(kind) {
  if (kind === null || kind === undefined || kind === '') return DASH;
  const text = String(kind);
  return KIND_LABELS[text] || text;
}

/** 95% 置信区间文本：-0.51 ~ -0.05；缺一端回「—」。 */
export function formatCi(low, high) {
  const lower = finiteNumber(low);
  const upper = finiteNumber(high);
  if (lower === null || upper === null) return DASH;
  return lower.toFixed(2) + ' ~ ' + upper.toFixed(2);
}

/**
 * 置信区间是否跨 0（含端点）。跨 0 时面板标「未见差异」——**不做显著 / 不显著的
 * 颜色结论**：那是统计软件的话，不是这个面板该下的判断（合同 §3.1）。
 */
export function ciCrossesZero(low, high) {
  const lower = finiteNumber(low);
  const upper = finiteNumber(high);
  if (lower === null || upper === null) return false;
  return lower <= 0 && upper >= 0;
}

/** 对比指标按 unit 格式化：%/token/次；其它单位给两位小数。 */
export function formatMetricValue(value, unit) {
  const number = finiteNumber(value);
  if (number === null) return DASH;
  if (unit === '%') return number.toFixed(1) + '%';
  if (unit === 'token') return formatTokens(number);
  if (unit === '次') return number.toFixed(2) + ' 次';
  return number.toFixed(2);
}

/** 带符号的差值：+0.28 / -0.28；0.00 不带符号（"-0.00" 读起来像 bug）。 */
export function formatSigned(value) {
  const number = finiteNumber(value);
  if (number === null) return DASH;
  const fixed = number.toFixed(2);
  if (Number(fixed) === 0) return fixed;
  return number > 0 ? '+' + fixed : fixed;
}

/** 会话 id 短串：session-00a67abf-… → 00a67abf（完整 id 进 title / 下钻命令）。 */
export function shortSessionId(value) {
  const text = String(value === null || value === undefined ? '' : value).trim();
  if (!text) return DASH;
  const prefixed = /^session-([0-9a-f]{8})/i.exec(text);
  if (prefixed) return prefixed[1];
  const bareHex = /^([0-9a-f]{8})(?:-|$)/i.exec(text);
  if (bareHex) return bareHex[1];
  const bare = text.startsWith('session-') ? text.slice('session-'.length) : text;
  return bare.slice(0, 8) || DASH;
}

/**
 * 时间短串：ISO / 毫秒时间戳 → 本地「10-31 20:40」；认不出回「—」。
 * 与 memory.js 的 shortTime 不同：这里不带年份（账本最近事件都在窗口内），缺省是「—」。
 */
export function timestampShort(value) {
  if (value === null || value === undefined || value === '') return DASH;
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return DASH;
  const pad = function (n) { return String(n).padStart(2, '0'); };
  return pad(date.getMonth() + 1) + '-' + pad(date.getDate()) + ' ' + pad(date.getHours()) + ':' + pad(date.getMinutes());
}

/**
 * 版本短串：插件 / 内核版本表列窄，只做「去掉提取器公共前缀 + unknown 归一」，
 * 不做截断（版本号截断后两个版本会看起来一样）。
 */
export function shortVersion(value) {
  const text = String(value === null || value === undefined ? '' : value).trim();
  if (!text) return DASH;
  if (text === 'unknown') return '未知';
  const prefix = 'xlink-memory-';
  return text.startsWith(prefix) ? text.slice(prefix.length) : text;
}

// —— 会话下钻（memory_effect_session） --------------------------------------

export const sessionStore = reactive({
  /** 当前请求的会话 id（原始 id，进命令）。 */
  sessionId: '',
  /** memory_effect_session 的最近一次成功返回；失败保留同会话的下钻数据。 */
  timeline: null,
  loading: false,
  error: '',
});

/** 清空下钻状态（关闭弹窗时调，避免下次打开先闪一眼上一个会话）。 */
export function resetSessionTimeline() {
  sessionStore.sessionId = '';
  sessionStore.timeline = null;
  sessionStore.loading = false;
  sessionStore.error = '';
}

/**
 * 读一个会话的时间线（只读、无正文）。
 * - 同一会话再次打开吃缓存；force 是弹窗里的「重试 / 刷新」。
 * - 换会话时先清掉上一条时间线（两个会话的节点混在一张表里比空态更糟）。
 * - 失败保留同会话的上一次数据、只设 error。
 */
export function loadSessionTimeline(sessionId, options) {
  const id = String(sessionId === null || sessionId === undefined ? '' : sessionId).trim();
  if (!id) return Promise.resolve(null);
  const force = !!(options && options.force);
  if (sessionStore.sessionId !== id) sessionStore.timeline = null;
  if (!force && sessionStore.sessionId === id && sessionStore.timeline) {
    return Promise.resolve(sessionStore.timeline);
  }
  sessionStore.sessionId = id;
  sessionStore.loading = true;
  sessionStore.error = '';
  // loading key 带会话 id：A 在途时打开 B 不能被重入守卫吞掉；同时每个回调都
  // 校验「当前仍是这个会话」，否则 A 的响应会写进 B 的弹窗。
  return withLoading('memoryEffectSession:' + id, function () {
    // IPC 参数是 camelCase（合同 §5 / 与 memory_effect_report 的 rangeDays 同一条约定）。
    return invoke('memory_effect_session', { sessionId: id })
      .then(function (timeline) {
        if (sessionStore.sessionId !== id) return sessionStore.timeline;
        if (!timeline || typeof timeline !== 'object') {
          sessionStore.error = '后端没有返回会话时间线。';
          return sessionStore.timeline;
        }
        sessionStore.timeline = timeline;
        return timeline;
      })
      .catch(function (error) {
        if (sessionStore.sessionId !== id) return sessionStore.timeline;
        sessionStore.error = effectErrorText(error);
        return sessionStore.timeline;
      })
      .finally(function () {
        if (sessionStore.sessionId === id) sessionStore.loading = false;
      });
  });
}

// —— P2：会话级随机对照实验（L3） -------------------------------------------
//
// 协议（合同 §1，必须与 UI 文案一致）：
// · 单元是**会话级随机化**：实验开始后新创建的会话在 agent/created 时向壳领一次分组；
//   已存在的会话不参与（不改变正在进行的对话行为）。
// · 默认 10% 会话进对照组（不注入记忆、也不排自动提取）；可在 5%–30% 间设定。
// · 时长 1–14 天，默认 7 天；到期自动失效（按 ends_at_ms 判断，没有后台定时器）。
// · 默认关闭，开始前 UI 二次确认；用户可随时停止，已产生的账本事件保留。
// · 结论级别 L3：只看随机分组后的会话级均值，**不与 L2 配对读数混算**。

/** 比例可选范围（百分数）与默认值（合同 §1）。 */
export const EXPERIMENT_RATIO_MIN = 5;
export const EXPERIMENT_RATIO_MAX = 30;
export const EXPERIMENT_DEFAULT_RATIO = 10;
export const EXPERIMENT_DEFAULT_DAYS = 7;
export const EXPERIMENT_MAX_DAYS = 14;

export const experimentStore = reactive({
  /** 最近一次开始 / 停止失败的文案（卡片内展示）；成功一次就清空。 */
  error: '',
  /** 命令是否在途（开始 / 停止按钮共用）。 */
  loading: false,
  /**
   * 开始 / 停止命令返回的最新实验状态。卡片优先用它，报告只作指标来源：
   * 命令成功后的强制刷新可能被 `withLoading('memoryEffect')` 的重入守卫吞掉，
   * 或扫描失败；只靠报告会出现「后端已经在跑、界面还显示未开展」。
   */
  state: null,
});

/** 毫秒时间戳 → 本地「10-31 22:00」；0 / 缺字段 / 非法值回「—」（0 表示「还没开始 / 没停止」）。 */
export function formatMsDate(value) {
  const number = finiteNumber(value);
  if (number === null || number <= 0) return DASH;
  return timestampShort(number);
}

/** 毫秒时长 → 人话（「42 分钟」「3 小时 12 分」）；缺字段或 0 回「—」。 */
export function formatDuration(ms) {
  const number = finiteNumber(ms);
  if (number === null || number <= 0) return DASH;
  const minutes = Math.round(number / 60000);
  if (minutes < 60) return `${minutes} 分钟`;
  const hours = Math.floor(minutes / 60);
  return `${hours} 小时 ${minutes % 60} 分`;
}

/** 百分数展示：10 → 10%、5.5 → 5.5%；缺字段回「—」。 */
export function ratioPercentText(value) {
  const number = finiteNumber(value);
  if (number === null) return DASH;
  const rounded = Math.round(number * 10) / 10;
  return (Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(1)) + '%';
}

/**
 * 实验状态文案：未开展 / 进行中 / 已停止 / 已到期（合同 §3 的四个状态）。
 *
 * active 由后端算好，前端不重新推导；这里只用 stopped_at_ms 与 ends_at_ms 区分
 * 「已停止」和「已到期」。nowMs 可传，测试用固定时钟。
 */
export function experimentStateText(state, nowMs) {
  if (!state || state.configured !== true) return '未开展';
  if (state.active === true) return '进行中';
  const stopped = finiteNumber(state.stopped_at_ms);
  if (stopped !== null && stopped > 0) return '已停止';
  const now = finiteNumber(nowMs) === null ? Date.now() : Number(nowMs);
  const ends = finiteNumber(state.ends_at_ms);
  if (ends !== null && ends <= now) return '已到期';
  // configured 但既没停也没到期（例如 started 在未来）：按未开展处理，不伪造「进行中」。
  return '未开展';
}

/**
 * 开始对照实验（合同 §2.2）。
 * IPC 参数是 camelCase：days、ratioBp（万分比，10% = 1000）。
 * 参数越界不静默 clamp——这是会改变行为的开关，直接用错误文案拒绝。
 * 成功后强制刷新报告（实验状态与指标都来自 report）；失败写 experimentStore.error。
 * 返回值：成功是 ExperimentState，失败是 null（调用方不必再 catch）。
 */
export function startExperiment(days, ratioPercent) {
  const dayValue = finiteNumber(days) === null ? EXPERIMENT_DEFAULT_DAYS : Math.trunc(Number(days));
  const percentValue = finiteNumber(ratioPercent) === null
    ? EXPERIMENT_DEFAULT_RATIO
    : Math.trunc(Number(ratioPercent));
  experimentStore.error = '';
  if (dayValue < 1 || dayValue > EXPERIMENT_MAX_DAYS) {
    experimentStore.error = '实验天数必须在 1–' + EXPERIMENT_MAX_DAYS + ' 天之间。';
    return Promise.resolve(null);
  }
  if (percentValue < EXPERIMENT_RATIO_MIN || percentValue > EXPERIMENT_RATIO_MAX) {
    experimentStore.error = '对照组比例必须在 ' + EXPERIMENT_RATIO_MIN + '%–' + EXPERIMENT_RATIO_MAX + '% 之间。';
    return Promise.resolve(null);
  }
  experimentStore.loading = true;
  return invoke('memory_effect_experiment_start', { days: dayValue, ratioBp: percentValue * 100 })
    .then(function (state) {
      // 命令返回的状态先落地：强制刷新可能被重入守卫吞掉或失败，界面不能因此
      // 停在「未开展」。报告读取成功后会带着同一份实验状态回来。
      experimentStore.state = state;
      return loadEffectReport({ force: true }).then(function () {
        return state;
      });
    })
    .catch(function (error) {
      experimentStore.error = effectErrorText(error);
      return null;
    })
    .finally(function () {
      experimentStore.loading = false;
    });
}

/**
 * 停止对照实验（合同 §2.2，幂等：没有可停的 / 已到期时后端返回当前状态）。
 * 成功后同样强制刷新报告；失败写 experimentStore.error。
 */
export function stopExperiment() {
  experimentStore.error = '';
  experimentStore.loading = true;
  return invoke('memory_effect_experiment_stop')
    .then(function (state) {
      experimentStore.state = state;
      return loadEffectReport({ force: true }).then(function () {
        return state;
      });
    })
    .catch(function (error) {
      experimentStore.error = effectErrorText(error);
      return null;
    })
    .finally(function () {
      experimentStore.loading = false;
    });
}

