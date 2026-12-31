// 模型用量统计：概览卡片「今日用量」与独立「模型用量」窗口的状态、
// 动作与纯展示函数。窗口由 Rust 侧 open_usage_window 弹出（?usage=1 挂载
// UsageWindow.vue），扫描与 90 天窗口聚合都在 Rust 侧（usage.rs）完成——
// 前端只拉取与呈现；B/M/K 单位、热力图分级、趋势堆叠与饼图角度是纯函数，
// 可被 node --test 直接覆盖。
import { reactive, ref } from 'vue';
import { invoke } from '../shell/bridge.js';
import { ipcCall } from '../shell/ipc-contract.js';
import { toastActionError } from '../shell/notify.js';
import { withLoading } from '../shell/loading.js';
import { singleFlight } from '../shell/async.js';

// 与 Rust RETENTION_DAYS 同源的展示口径：tooltip 里的「超过 90 天自动丢弃」。
export const RETENTION_DAYS = 90;

export const usage = reactive({
  // 独立窗口内 force 重扫的 loading（首次全量可能要几秒）。
  loading: false,
  // get_model_usage 的返回；null = 尚未拉到过。
  data: null,
  // 各外部来源的最近一次视图：切页签时先用它顶住，不让整块面板空白；
  // 后端缓存命中时响应很快，未命中/过期仍由后端扫描更新。
  externalCache: {},
  // 用户选中的**外部来源**（ChatGPT / MiniMax / Orca 三个页签）。
  //
  // 页签单选：选中的那一个来源才会被扫描，其余一个字节都不读。持久化的真值
  // 在 Rust 侧（按壳模式存），这里是它的一份镜像——后端每次返回的
  // `external_sources` 都是最新的，页签状态从那里回填，不在前端另存一份。
  externalSources: { codex: true, minimax: false, orca: false },
});

// 外部工具页签：**顺序即迁移顺序**。旧版三个勾选框里第一个为 true 的来源
// 就是升级后选中的页签；全 false 时默认第一个（ChatGPT）。
export const EXTERNAL_SOURCE_TABS = [
  { source: 'codex', label: 'ChatGPT' },
  { source: 'minimax', label: 'MiniMax' },
  { source: 'orca', label: 'Orca' },
];

export const DEFAULT_EXTERNAL_SOURCE = EXTERNAL_SOURCE_TABS[0].source;

// 覆盖条的状态码 → 界面文案与展示顺序。后端仍按本机探测返回四态，界面只呈现
// 实际有数据的来源（「精确」「仅额度」），过滤「无数据」「未安装」。
export const EXTERNAL_COVERAGE_STATUS_ORDER = ['exact', 'quota_only'];

export const EXTERNAL_COVERAGE_STATUS_LABELS = {
  exact: '精确',
  quota_only: '仅额度',
  no_data: '无数据',
  not_installed: '未安装',
};

const EXTERNAL_COVERAGE_DESCRIPTIONS = {
  codex: {
    exact: '计入合计',
  },
  minimax: {
    exact: '桌面端与命令行工具',
  },
  orca: {
    exact: 'Orca 内各 agent 用量',
  },
  gemini: {
    quota_only: '只有套餐额度，没有逐会话用量',
  },
};

const DEFAULT_COVERAGE_DESCRIPTIONS = {
  exact: '计入合计',
  quota_only: '只有套餐额度，没有逐会话用量',
};

export function isVisibleCoverageStatus(status) {
  return EXTERNAL_COVERAGE_STATUS_ORDER.includes(status);
}

export function coverageStatusLabel(status) {
  return EXTERNAL_COVERAGE_STATUS_LABELS[status] || '未知';
}

export function coverageDescription(source, status) {
  const bySource = EXTERNAL_COVERAGE_DESCRIPTIONS[source];
  if (bySource && Object.prototype.hasOwnProperty.call(bySource, status)) {
    return bySource[status];
  }
  return DEFAULT_COVERAGE_DESCRIPTIONS[status] || '';
}

// 覆盖条条目归一化：只保留有数据的来源（精确 / 仅额度），用用户语言映射说明，
// 不透传后端探测路径或内部文件名。
export function normalizeCoverage(items) {
  return (Array.isArray(items) ? items : [])
    .filter((item) => item && item.label && isVisibleCoverageStatus(String(item.status || '')))
    .map((item) => {
      const source = String(item.source || '');
      const status = String(item.status || '');
      return {
        source,
        label: String(item.label),
        status,
        statusLabel: coverageStatusLabel(status),
        detail: coverageDescription(source, status),
      };
    });
}

// 页面级来源覆盖：同一份本机覆盖数组挂在每条外部来源结果上，页面公共区直接
// 取当前响应里的第一份非空覆盖列表，不依赖三方工具页签内部状态。
export function usageCoverageItems(data) {
  const list = Array.isArray(data && data.external) ? data.external : [];
  const preferred = selectedExternalSource(data && data.external_sources);
  const entry =
    list.find((item) => item && item.source === preferred && Array.isArray(item.coverage) && item.coverage.length) ||
    list.find((item) => item && Array.isArray(item.coverage) && item.coverage.length);
  return normalizeCoverage(entry && entry.coverage);
}

// 本机已安装来源的原始名册：从第一份非空 `coverage` 里原样取四态，不按可见性
// 过滤。页签显隐与覆盖 chip 是两套口径——前者要区分「无数据」与「未安装」。
export function externalCoverageRoster(data) {
  const list = Array.isArray(data && data.external) ? data.external : [];
  const entry = list.find(
    (item) => item && Array.isArray(item.coverage) && item.coverage.length
  );
  if (!entry) return [];
  return entry.coverage
    .filter((item) => item && item.source)
    .map((item) => ({
      source: String(item.source),
      label: String(item.label || ''),
      status: String(item.status || ''),
    }));
}

// 按安装情况决定显示哪些外部来源页签：状态不是 `not_installed` 即视为已安装，
// `no_data`（有目录但还没读到用量）也要显示空态。没有 coverage 时 fail open
// 返回全部页签——加载中或一次扫描失败不该把页签藏光。
export function installedExternalTabs(data) {
  const roster = externalCoverageRoster(data);
  // 副本：调用方 / 组件不得误改共享的页签常量。
  if (!roster.length) return [...EXTERNAL_SOURCE_TABS];
  const installed = new Set(
    roster.filter((item) => item.status !== 'not_installed').map((item) => item.source)
  );
  return EXTERNAL_SOURCE_TABS.filter((tab) => installed.has(tab.source));
}

// 自动重选的下一步动作。`attempted` 是本次挂载里已经自动尝试过的不可用来源：
// 落盘失败会把 activeSource 回滚回原值，若不再设防，watch 会被这次回滚再次
// 触发，形成无限重试与连续 toast。
//
// 返回 `{ action: 'none' | 'reselect', source?, attempted }`，调用方只把
// `attempted` 写回，并在 `action === 'reselect'` 时切换。规则：
// 无可用页签保持现状；切换在途保持现状（activeSource 会先乐观指向目标，
// 此时不能当作已成功，否则失败回滚会丢掉守卫）；选中来源稳定可用后清空
// attempted；同一不可用来源已试过则不再重试；其余情况选第一个可用页签。
export function nextAutoReselectSource({ tabs, selected, loading, attempted = null } = {}) {
  const list = Array.isArray(tabs) ? tabs : [];
  if (!list.length) return { action: 'none', attempted };
  if (loading) return { action: 'none', attempted };
  if (list.some((tab) => tab && tab.source === selected)) {
    return { action: 'none', attempted: null };
  }
  if (!selected || attempted === selected) return { action: 'none', attempted };
  return { action: 'reselect', source: list[0].source, attempted: selected };
}

// 公共 chip 摘要：只统计可见来源（精确 / 仅额度），如 `3 精确 · 1 仅额度`。
export function coverageSummary(rows) {
  const counts = new Map();
  for (const row of Array.isArray(rows) ? rows : []) {
    if (!row || !isVisibleCoverageStatus(row.status)) continue;
    counts.set(row.status, (counts.get(row.status) || 0) + 1);
  }
  return EXTERNAL_COVERAGE_STATUS_ORDER
    .filter((status) => counts.get(status) > 0)
    .map((status) => `${counts.get(status)} ${coverageStatusLabel(status)}`)
    .join(' · ');
}

// 清理外部来源 note 中的归因实现细节、路径与内部文件名：保留真正的异常/空态提示，
// 去掉「已按启动入口排除 N 个由 Orca 启动的 Codex 会话」这类正常归因流水与本机路径。
export function formatExternalNote(raw) {
  if (!raw) return '';
  let text = String(raw);
  // 正常的 Orca 启动入口归因排除说明属于实现细节，不在正文重复提示。
  text = text.replace(/已按启动入口排除\s*\d+\s*个由\s*Orca\s*启动的\s*Codex\s*会话(?:（归\s*Orca\s*页签）)?[。；;]?/g, '');
  // 将常见含路径/文件名的后端提示收敛为用户语言。
  text = text.replace(
    /未找到\s*Codex\s*的本机数据目录(?:（[^）]*）|：[^\s。；;]+)?[。；;]?/g,
    '未找到本机 ChatGPT 用量数据。',
  );
  text = text.replace(
    /未找到\s*MiniMax(?:\s*desktop)?\s*的本机数据目录(?:（[^）]*）|：[^\s。；;]+)?[。；;]?/gi,
    '未找到本机 MiniMax 用量数据。',
  );
  text = text.replace(
    /未找到\s*Orca\s*的\s*(OpenCode|Codex)\s*用量文件：[^（。\n]+（([^）]+)）[。；;]?/g,
    '尚未生成 Orca 的 $1 用量记录（$2）。',
  );
  text = text.replace(
    /[^\s。；;]*只能按「忽略 WAL」的方式读取（MiniMax 没在运行时），最近几分钟的记录可能不在账里[。；;]?/g,
    'MiniMax 未运行时只能读取已落盘记录，最近几分钟的用量可能暂未计入。',
  );
  text = text.replace(
    /(\d+)\s*个原生\s*Codex\s*会话文件无法从文件名解析\s*uuid，未参与\s*Orca\s*归因排除[。；;]?/g,
    '有 $1 条 ChatGPT 记录无法匹配归因，已按原样计入。',
  );
  text = text.replace(
    /近\s*90\s*天内没有读到\s*Codex\s*的会话用量记录(?:（[^）]*）)?[。；;]?/g,
    '近 90 天内暂无 ChatGPT 用量记录。',
  );
  // 兜底清除残留的磁盘路径、用户目录与内部文件名。
  text = text
    .replace(/[A-Za-z]:\\[^\s：，。；（）()]+/g, '')
    .replace(/~\/[^\s：，。；（）()]+/g, '')
    .replace(/\/(?:Users|home|var|tmp|opt|etc|Library|Applications)\/[^\s：，。；（）()]+/g, '')
    .replace(
      /\b(?:runtime-state\.sqlite|sqlite\.db|orca-opencode-usage\.json|orca-codex-usage\.json|agy\.exe)\b/gi,
      '',
    )
    .replace(/(?:^|[\s（(])\.(?:codex|minimax|copilot|claude)\b/gi, '')
    .replace(/[：:]\s*(?=[，。；）)]|$)/g, '')
    .replace(/\s{2,}/g, ' ')
    .trim();
  return text;
}

// 旧布尔设置 → 选中页签。只认已登记的来源，顺序固定为 ChatGPT → MiniMax →
// Orca；全 false / 字段缺失都回落到默认页签，**不丢**旧值里的第一个选择。
export function selectedExternalSource(sources) {
  const found = EXTERNAL_SOURCE_TABS.find((tab) => !!(sources && sources[tab.source]));
  return found ? found.source : DEFAULT_EXTERNAL_SOURCE;
}

// 页签 → 后端那份三布尔请求。始终只有一个 true；未知来源回落到默认页签。
export function externalSourceSelection(source) {
  const selected = EXTERNAL_SOURCE_TABS.some((tab) => tab.source === source)
    ? source
    : DEFAULT_EXTERNAL_SOURCE;
  return {
    codex: selected === 'codex',
    minimax: selected === 'minimax',
    orca: selected === 'orca',
  };
}

// 页签的 roving tabindex 键盘导航：返回目标下标，不认识的键返回 null。
// 只处理 WAI-ARIA tabs 的标准横向键位；左右循环，Home / End 落到首尾。
// 页面级页签（「套餐额度」/「工作台用量」/「三方工具」/「AI 账号」）与外部来源页签共用这一份键位表。
export function tabKeyTarget(key, index, count) {
  if (!Number.isInteger(index) || !Number.isInteger(count) || count <= 0) return null;
  if (key === 'ArrowRight') return (index + 1) % count;
  if (key === 'ArrowLeft') return (index - 1 + count) % count;
  if (key === 'Home') return 0;
  if (key === 'End') return count - 1;
  return null;
}

// 保留旧导出：外部来源页签的键盘处理与 `usageExternal` 判据都读这个名字。
export function externalSourceKeyTarget(key, index, count) {
  return tabKeyTarget(key, index, count);
}

// 外部工具页签的活动态与切换动作。放在 store 这一层是为了能单测「切换失败要
// 回滚」：组件只负责渲染与 toast，不各自维护一份选中状态。
export function useExternalSourceTabs() {
  const activeSource = ref(DEFAULT_EXTERNAL_SOURCE);

  async function selectSource(source) {
    const next = EXTERNAL_SOURCE_TABS.some((tab) => tab.source === source)
      ? source
      : DEFAULT_EXTERNAL_SOURCE;
    if (next === activeSource.value) return;
    const previous = activeSource.value;
    activeSource.value = next;
    try {
      // 先落盘再刷新；后端命中 90s 新鲜缓存时秒回，未缓存/过期才扫描。
      // 失败时后端偏好与前端镜像由 setExternalSources 回滚，这里只把展示中的
      // 活动页签退回原值。
      await setExternalSources(externalSourceSelection(next));
    } catch (error) {
      activeSource.value = previous;
      throw error;
    }
  }

  // 后端返回的已保存页签是唯一真值；旧多选文件也经这里归一。
  function sync(saved) {
    activeSource.value = selectedExternalSource(saved);
  }

  return { activeSource, selectSource, sync };
}

// 概览只请求内核用量，不改写详情或外部来源。
export const usageSummary = reactive({ data: null });

// 卡片摘要的最小请求间隔：概览页反复挂载也不该反复触发扫描。
const SUMMARY_TTL_MS = 60_000;
let summaryLoadedAt = 0;

// 请求序号：只有**最后一次发起**的拉取可以落地。两个并发请求谁先返回不保证
// （窗口首次刷新还在跑时切外部来源页签会再发一次），先发起的那份（旧偏好）后到
// 会把新结果冲掉，并把页签状态回填成旧的——界面上表现为「切了又弹回去」。
let usageSeq = 0;

// --- 纯展示函数 ---------------------------------------------------------------

// Token 计数统一走 B / M / K 标准单位（与示意图的标注一致），原值留在
// tooltip / title 里。单位换算后**精确到小数点后两位**（toFixed 截齐，
// 不做有效数字收缩——统计数字的位数一致性比短更重要）；<1000 的原始
// 计数本身就是整数，按整数展示。
export function formatTokens(value) {
  const n = Number(value) || 0;
  if (n >= 1e9) return (n / 1e9).toFixed(2) + 'B';
  if (n >= 1e6) return (n / 1e6).toFixed(2) + 'M';
  if (n >= 1e3) return (n / 1e3).toFixed(2) + 'K';
  return String(Math.round(n));
}

// 时间范围切换器的选项（今日 / 7 / 15 / 30 / 60 / 90 天）。Rust 侧恒返回
// 完整 90 天的日序列，切换范围只是展示层切片，不触发重扫。3 天档已移除
// （与 7 天信息重合度高），今日按需求保留。窗口默认落在 7 天。
export const RANGE_OPTIONS = [
  { days: 1, label: '今日' },
  { days: 7, label: '7 天' },
  { days: 15, label: '15 天' },
  { days: 30, label: '30 天' },
  { days: 60, label: '60 天' },
  { days: 90, label: '90 天' },
];

// 取窗口末尾的 N 天。days 恒为升序、缺日补零的完整序列（Rust 保证），
// 所以切片天然连续。
export function sliceDays(days, rangeDays) {
  const list = days || [];
  return rangeDays >= list.length ? list : list.slice(list.length - rangeDays);
}

// `YYYY-MM-DD` → 周一…周日，热力图 hover 明细用。解析按 UTC 午夜日期
// 字面量，避免本地时区把日期拨到前一天。
const WEEKDAY_LABELS = ['周一', '周二', '周三', '周四', '周五', '周六', '周日'];

export function weekdayLabel(date) {
  if (typeof date !== 'string') return '';
  const parts = date.split('-').map(Number);
  if (parts.length !== 3 || parts.some((n) => !Number.isFinite(n))) return '';
  const [year, month, day] = parts;
  return WEEKDAY_LABELS[(new Date(Date.UTC(year, month - 1, day)).getUTCDay() + 6) % 7];
}

function pad2(value) {
  return String(value).padStart(2, '0');
}

// 上次扫描时间 → 页头紧凑文案。同一天只给「时:分 更新」，跨天补「月日」。
// `nowMs` 可注入，跨天分支才测得住；日期按运行环境本地时区解释。
export function formatUsageUpdatedAt(ms, nowMs = Date.now()) {
  const value = Number(ms);
  if (!Number.isFinite(value) || value <= 0) return '尚未更新';
  const date = new Date(value);
  const now = new Date(Number(nowMs) || Date.now());
  const time = `${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
  const sameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();
  return sameDay ? `${time} 更新` : `${date.getMonth() + 1}月${date.getDate()}日 ${time} 更新`;
}

// 上次扫描时间 → tooltip 里的完整本地时间：`2026/12/6 18:15:06`。
// 不用 toLocaleString：输出形状会随系统区域设置漂移，判据与截图都钉不住。
export function formatUsageScannedAt(ms) {
  const value = Number(ms);
  if (!Number.isFinite(value) || value <= 0) return '';
  const date = new Date(value);
  return (
    `${date.getFullYear()}/${date.getMonth() + 1}/${date.getDate()} ` +
    `${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`
  );
}

// `provider/model` 键 → 模型名（只留斜杠后的部分）。展示位一律只出模型名：
// provider 前缀太长会把名字挤成「zai-coding-cn/glm-5…」，而模型名才是用户
// 认得出的东西；provider 在模型列表里另有单独一列。拿不到斜杠时（趋势图里
// 合成的「其他」段）原样返回，键只按**第一个**斜杠拆——键形如
// `opencode-go/openai/gpt` 时模型名仍是 `openai/gpt`。
export function modelName(key) {
  const text = String(key ?? '');
  const slash = text.indexOf('/');
  return slash >= 0 ? text.slice(slash + 1) : text;
}

// 把一段日序列聚合成该范围的汇总：总 tokens / 请求次数 / 活跃天数与
// 按模型合计（tokens 降序）。模型的 provider / model 从键拆回，供列表
// 行展示；范围内拿不到每模型的请求次数（日账只存 tokens），需要时再扩
// 后端 DayUsageView。
export function summarizeDays(days) {
  const perModel = new Map();
  let tokens = 0;
  let requests = 0;
  let activeDays = 0;
  for (const day of days || []) {
    tokens += day.tokens;
    requests += day.requests;
    if (day.requests > 0) activeDays += 1;
    for (const [key, modelTokens] of Object.entries(day.models || {})) {
      if (modelTokens > 0) perModel.set(key, (perModel.get(key) || 0) + modelTokens);
    }
  }
  const models = [...perModel.entries()]
    .map(([key, modelTokens]) => {
      const slash = key.indexOf('/');
      return {
        key,
        provider: slash >= 0 ? key.slice(0, slash) : key,
        model: modelName(key),
        tokens: modelTokens,
      };
    })
    .sort((a, b) => b.tokens - a.tokens || (a.key < b.key ? -1 : 1));
  return { tokens, requests, activeDays, models };
}

export function formatPercent(ratio) {
  return ((ratio || 0) * 100).toFixed(1) + '%';
}

/// 概览「今日模型用量 Top 3」的数据源。
///
/// 只读后端 `today_models`（与 `today_tokens` / `today_requests` 同一次日期命中
/// 算出来的），不在前端按 `days` 再找一遍「今天是哪一天」——那是第二套今日口径，
/// 正是 2026-09-30 两个面板显示两个数的成因。`limit` 只是展示层截断，不改变
/// 排序（后端已按 tokens 降序）。缺字段 / 坏条目都退化为空，不产生 NaN。
export function todayTopModels(data, limit = 3) {
  const list = Array.isArray(data && data.today_models) ? data.today_models : [];
  return list
    .map((item) => {
      const key = String((item && item.key) || '');
      return {
        key,
        model: item && item.model ? String(item.model) : modelName(key),
        tokens: Number((item && item.tokens) || 0),
      };
    })
    .filter((item) => item.tokens > 0)
    .slice(0, Math.max(0, limit));
}

// 模型配色：按 tokens 降序循环取用的主题同源 8 色。
// Kami 合同 §4.1：图表分类色只认 theme.css 的 --chart-1..8（两主题各一份）。
const MODEL_COLORS = ['var(--chart-1)', 'var(--chart-2)', 'var(--chart-3)', 'var(--chart-4)', 'var(--chart-5)', 'var(--chart-6)', 'var(--chart-7)', 'var(--chart-8)'];

export function modelColor(index) {
  return MODEL_COLORS[((index % MODEL_COLORS.length) + MODEL_COLORS.length) % MODEL_COLORS.length];
}

/// Top 3 名次奖杯的展示定义，概览「今日模型用量」与「工作台用量」列表共用。
export const TOP_RANKS = [
  { label: '冠军', color: 'var(--medal-gold)' },
  { label: '亚军', color: 'var(--medal-silver)' },
  { label: '季军', color: 'var(--medal-bronze)' },
];

// 热力图 5 档：0 = 无用量；1–4 按非零日的 25/50/75 分位切分（GitHub 风格）。
// 用分位而不是 tokens/max 的比例，单日尖峰才不会把其余日子全压成最浅色。
export function heatLevels(days) {
  const nonzero = (days || [])
    .map((d) => d.tokens)
    .filter((t) => t > 0)
    .sort((a, b) => a - b);
  const pick = (p) => nonzero[Math.min(nonzero.length - 1, Math.floor(p * nonzero.length))];
  const q1 = pick(0.25);
  const q2 = pick(0.5);
  const q3 = pick(0.75);
  return (days || []).map((d) => {
    if (!(d.tokens > 0)) return 0;
    if (d.tokens <= q1) return 1;
    if (d.tokens <= q2) return 2;
    if (d.tokens <= q3) return 3;
    return 4;
  });
}

// 把升序的日序列排成 GitHub 式周列：外层是周（列），内层恒 7 格
// （行 = 周一..周日），首列按第一天的星期补 null 占位。日序列必须连续
// （Rust 侧恒补齐整个窗口的零日）。
export function heatmapColumns(days) {
  const list = days || [];
  if (!list.length) return [];
  const columns = [];
  let column = new Array(isoWeekday(list[0].date)).fill(null);
  for (const day of list) {
    column.push(day);
    if (column.length === 7) {
      columns.push(column);
      column = [];
    }
  }
  if (column.length) {
    while (column.length < 7) column.push(null);
    columns.push(column);
  }
  return columns;
}

// ISO 星期：周一=0 … 周日=6。`YYYY-MM-DD` 按日期字面量解析（UTC 午夜），
// 避免 `new Date('YYYY-MM-DD')` 在本地时区解释下的歧义。
function isoWeekday(date) {
  const [year, month, day] = date.split('-').map(Number);
  return (new Date(Date.UTC(year, month - 1, day)).getUTCDay() + 6) % 7;
}

// 趋势柱状图的堆叠：取用量最大的前 topN 个模型，其余并入「其他」。
// 返回每天的段列表（自下而上即图例顺序）与全窗口最大日用量。
export function stackTrend(days, models, topN = 5) {
  const list = days || [];
  const top = (models || []).slice(0, topN).map((m) => m.key);
  const topSet = new Set(top);
  const rows = list.map((day) => {
    const parts = [];
    let other = 0;
    for (const [key, tokens] of Object.entries(day.models || {})) {
      if (topSet.has(key)) {
        parts.push({ key, tokens });
      } else {
        other += tokens;
      }
    }
    // 段按全窗口模型排序摆放，保证同一模型在所有柱子里颜色一致。
    parts.sort((a, b) => top.indexOf(a.key) - top.indexOf(b.key));
    if (other > 0) parts.push({ key: '其他', tokens: other });
    return { date: day.date, tokens: day.tokens, requests: day.requests, parts };
  });
  const max = Math.max(1, ...rows.map((r) => r.tokens));
  return { rows, max };
}

// 环形图的扇区：前 topN 个模型 + 「其他」。offset/dash 直接是
// stroke-dasharray 可用的弧长（以半径 1 归一，乘上周长即可）。
export function donutSlices(models, topN = 6) {
  const list = models || [];
  const head = list.slice(0, topN);
  const tailTokens = list.slice(topN).reduce((sum, m) => sum + m.tokens, 0);
  const total = list.reduce((sum, m) => sum + m.tokens, 0) || 1;
  const slices = head.map((m) => ({ key: m.key, tokens: m.tokens, ratio: m.tokens / total }));
  if (tailTokens > 0) slices.push({ key: '其他', tokens: tailTokens, ratio: tailTokens / total });
  let acc = 0;
  for (const slice of slices) {
    slice.start = acc;
    acc += slice.ratio;
  }
  return slices;
}

// --- 状态动作 ---------------------------------------------------------------

// 概览卡片「模型用量」按钮：弹出独立窗口（建窗在 Rust 侧新线程完成，
// 与日志「全屏」同一条路）。只挂本按钮 loading 与失败提示——扫描进度
// 由新窗口自己的加载态呈现。
export function openUsageWindow() {
  return withLoading('openUsageWindow', () =>
    invoke('open_usage_window').catch((e) =>
      toastActionError('打开模型用量窗口失败', e, '请重试；若持续失败，请到「查看日志」了解详情', 5000)
    )
  );
}

// 卡片摘要：60s 内直接用上次结果。失败静默（卡片的数字是锦上添花，
// 独立窗口里才有真正的错误提示与重试按钮）。
export const loadUsageSummary = singleFlight(async () => {
  if (summaryLoadedAt && Date.now() - summaryLoadedAt < SUMMARY_TTL_MS) return usageSummary.data;
  try {
    // 卡片**不扫**外部来源：它不显示那些数据，也不该为它们付扫描成本。
    // 显式传全 `false` 而不是省略——省略的语义是「按已保存的页签扫」。
    usageSummary.data = await ipcCall('get_model_usage', {
      force: false,
      external: { codex: false, minimax: false, orca: false },
    });
    summaryLoadedAt = Date.now();
  } catch {
    // 静默：下次进入概览页再试。
  }
  return usageSummary.data;
});

// 窗口内拉取。`force` 默认 true（打开窗口/用户刷新走它），越过内核账目
// 的 90s 新鲜度窗口与 300s 落盘去抖，保证打开与刷新看到的是刚扫完的账。
//
// `external` 省略 = 用后端**已保存的**页签（窗口首次打开走这条：一次
// 调用既拿到选中来源又拿到数据）；显式给出 = 只取给定的那些来源。
//
// `externalForce` 是**外部来源专属的**「无视新鲜度窗口」开关，与 `force` 分开：
// 只有用户点「刷新」才传 true。切页签走 false——后端在 90s 窗口内直接复用
// 该来源的缓存；缓存缺失或过期时照样自动扫描，不会把空账当成结果。
export async function refreshUsage(external, externalForce = false, force = true) {
  const seq = ++usageSeq;
  usage.loading = true;
  try {
    const data = await ipcCall('get_model_usage', {
      force,
      external: external || null,
      // 线上名是 camelCase（Tauri command 参数默认改名），不是 Rust 的
      // `external_force`——发错名字时后端拿到 None，强制刷新静默退化成吃缓存。
      externalForce: externalForce,
    });
    // 只有最新一次请求的结果能落地：并发的旧请求不能冲掉新数据，也不能把
    // 页签状态回填成旧的（界面上表现为「切了又弹回去」）。
    if (seq !== usageSeq) return;
    usage.data = data;
    const cached = { ...usage.externalCache };
    for (const entry of Array.isArray(data?.external) ? data.external : []) {
      if (entry && entry.source) cached[entry.source] = entry;
    }
    usage.externalCache = cached;
    syncExternalSources(usage.data);
  } catch (e) {
    // 旧请求的失败不再单独 toast：它的结果本来就不该被采纳。
    if (seq === usageSeq) {
      toastActionError(
        '读取模型用量失败',
        e,
        '请点击「刷新」重试；若持续失败，请到「查看日志」了解详情',
        6000
      );
    }
  } finally {
    if (seq === usageSeq) usage.loading = false;
  }
}

// 切换外部来源页签：先持久化（Rust 侧按壳模式存），再刷新数据。
//
// **先存后取**：存完再取，拿到的数据与已保存的页签一定对得上；反过来会出现
// 「界面上切了、盘上没存」的窗口期，关掉窗口就丢。
//
// 切页签不再强制重扫：内核账走缓存（切页签不改变工作台数据），外部来源由
// 后端按 90s 新鲜度窗口复用缓存；缓存里没有或已过期时后端会自动扫描该来源。
// 每次切页签都 force 会让来回切换反复全量扫描（MiniMax 1s、Codex 更久）。
export async function setExternalSources(sources) {
  const next = externalSourceSelection(selectedExternalSource(sources));
  const previous = { ...usage.externalSources };
  usage.externalSources = next;
  try {
    await invoke('set_usage_external_sources', { sources: next });
    await refreshUsage(next, false, false);
  } catch (error) {
    // 落盘失败时前端镜像跟着退回：否则界面显示已切走，盘上仍是旧页签。
    usage.externalSources = previous;
    throw error;
  }
}

// 把后端返回的**已保存**页签同步到前端镜像。
//
// 真值只有一份（Rust 侧那个文件）；前端这份只是镜像，所以每次拉取都以
// 后端返回的为准——不用本地另存一份，免得两边分叉。后端已把旧多选文件迁移
// 成单选；这里仍走一遍 `selectedExternalSource`，防御旧响应 / 手工改文件。
function syncExternalSources(data) {
  const saved = (data && data.external_sources) || null;
  if (!saved) return;
  usage.externalSources = externalSourceSelection(selectedExternalSource(saved));
}

/// 「今日」的唯一口径。概览卡片与独立窗口**都走这里**。
///
/// 这不是封装洁癖：两处各算各的必然漂移。窗口此前取 `sliceDays(days, 1)`
/// ——日序列的最后一天——而 Rust 恰恰会把**晚于今天的异常日期**（时钟漂移 /
/// 手改 session 文件）追加到序列末尾，所以「最后一天」未必是今天
/// （`612ecde` 当时在后端把 `days.last()` 换成按日期精确匹配，窗口这侧却
/// 原样留着同一个坑）。tokens 与 requests 由后端**同一次**匹配算出，这里
/// 不做任何再推导，也就无从分叉。
export function todayUsage(data) {
  return {
    tokens: Number((data && data.today_tokens) || 0),
    requests: Number((data && data.today_requests) || 0),
  };
}

// 概览卡片挂载期间的定时刷新。卡片此前**只在 onMounted 拉一次**就再也不更新，
// 而独立窗口每次打开都 force 重扫还带手动刷新——同一份统计于是长期对不上，
// 且卡片那侧永远不会自己追上。间隔取 SUMMARY_TTL_MS，让 TTL 守卫自己决定
// 何时真的发请求：闲置时不发，最多 60s 落后一次账。
let refreshTimer = null;

export function setUsageAutoRefresh(on) {
  if (on === (refreshTimer !== null)) return;
  if (!on) clearInterval(refreshTimer);
  refreshTimer = on ? setInterval(() => loadUsageSummary(), SUMMARY_TTL_MS) : null;
}
