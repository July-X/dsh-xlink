// 诊断相关的展示映射：stage / status / cause 的中文名与语义色。
//
// **未知取值必须显示出来，不能悄悄丢弃。** 后端允许写入任意 stage /
// status / cause（原样保留是 `run.rs` 的纪律），旧壳读到新取值时如果
// 直接丢掉，用户看到的时间线会「缺一块」——而缺的那块恰恰是新版才有
// 的信息，正是他最想知道的。所以三张表都走「查不到 → 显式标未知」。
import { relativeTimeLabel, tildePath } from '../shell/labels.js';

/** 启动 / 预检 / 恢复 / 排查的阶段。顺序即时间线默认展示顺序。 */
export const STAGE_LABELS = {
  'resolve-instance': '定位当前环境',
  'detect-node': '检查 Node.js',
  'resolve-pnpm': '准备 pnpm',
  'prepare-wiring': '准备插件配置',
  'spawn-kernel': '启动工作台进程',
  'wait-ready': '等待服务就绪',
  'health-check': '检查工作台状态',
  'record-startup-ok': '保存正常状态备份',
  retry: '自动重试',
  'sandbox-create': '准备隔离测试环境',
  baseline: '确认基础环境正常',
  'install-candidate': '试装目标插件',
  'probe-candidate': '启动隔离环境并验证',
  report: '生成检查报告',
  // 恢复（后端 `operation_run::restore_stage`）
  prepare: '检查恢复条件',
  apply: '写入备份配置',
  verify: '恢复后检查',
  backup: '保存恢复前备份',
  // 排查（后端 `operation_run::bisect_stage`）
  select: '选择待查插件',
  probe: '逐轮验证插件组合',
  conclude: '整理排查结果',
  abort: '中止排查',
};

/**
 * 运行记录 / 事件状态 → 文案 + 语义色。
 *
 * **时间线上的事件**用短标签（「已完成」），**运行记录的头部**用整句
 * （`RUN_HEADLINE`）——后者出现在卡片顶部，用户第一眼读的是那一行，
 * 短标签在那里会读成「已完成」而不是「工作台已启动，但有告警」。
 */
export const STATUS_META = {
  running: { label: '进行中', tone: 'active' },
  success: { label: '已完成', tone: 'ok' },
  warning: { label: '有告警', tone: 'warn' },
  failure: { label: '失败', tone: 'bad' },
  inconclusive: { label: '未能完成', tone: 'unknown' },
  canceled: { label: '已取消', tone: 'muted' },
};

/** 运行记录卡片头部的一行结论（设计 §5.2 的状态表）。 */
export const RUN_HEADLINE = {
  running: '正在启动工作台',
  success: '工作台已启动',
  warning: '已启动，有告警',
  failure: '工作台未能启动',
  inconclusive: '原因线索不足，暂无法判断具体问题',
  canceled: '用户中止了本次操作',
};

/** 该状态需要给「重试启动」这个动作。`inconclusive` 不给：它不是失败。 */
export function isRetryable(status) {
  return ['failure', 'warning', 'canceled', 'inconclusive'].includes(String(status || ''));
}

/** 归因 → 中文名。空值单独处理：它表示「后端没给归因」，不是「归因未知」。 */
export const CAUSE_LABELS = {
  environment: '环境问题',
  kernel: '内核',
  plugin: '插件',
  skill: '技能',
  frontend: '工作台前端',
  crash: '内核意外退出',
  unknown: '未知原因',
};

/** 运行类型 → 页面标题用语。 */
export const KIND_LABELS = {
  startup: '启动诊断',
  // 概览「查看状态」打开的就是这一类：它读的是状态快照，不是一次运行记录。
  kernel: '工作台状态',
  'plugin-precheck': '插件安全检查',
  restore: '恢复详情',
  bisect: '排查详情',
};

/**
 * 恢复 / 排查的卡片头部结论，按 kind 分开。
 *
 * **为什么不给这两种 kind 复用 `RUN_HEADLINE`**：那张表的每句话主语都是
 * 「工作台」，而恢复做的是改配置、排查做的是缩小插件范围——套过去会写出
 * 「工作台已启动」这种与操作毫无关系的结论。查不到就退回短标签，而不是
 * 编一句。
 *
 * `bisect.success` 写「已收窄到最小可疑组合」而不是「已找到根因」：组合
 * 效应会让二分停在一个不可修的答案上（设计 §11.1）。
 */
export const OPERATION_HEADLINE = {
  restore: {
    running: '正在恢复到所选备份',
    success: '已恢复到所选备份',
    warning: '已恢复，但有部分配置被跳过',
    failure: '恢复没有完成',
    inconclusive: '已执行恢复，但暂无法确认环境是否可用',
    canceled: '已取消恢复',
  },
  bisect: {
    running: '正在逐轮排查插件问题',
    success: '已缩小到最小可疑插件范围',
    warning: '已得到初步排查结果，但部分轮次未能完成测试',
    failure: '排查没能继续进行',
    inconclusive: '线索不足，暂时无法判断',
    canceled: '已取消排查',
  },
};

/**
 * 运行记录卡片头部的那一句结论。
 *
 * 四种 kind 各查各的表——这是**故意不合并**的：合并成一张就等于让「恢复
 * 成功」复用「工作台已启动」的措辞，而那句话对恢复没有任何意义。
 */
export function headlineFor(run) {
  const status = String(run?.status ?? '');
  const kind = String(run?.kind ?? '');
  const table = kind === 'startup' ? RUN_HEADLINE : OPERATION_HEADLINE[kind];
  if (table && table[status]) return table[status];
  return statusMeta(status).label;
}

/**
 * 一次运行**应该经过**的阶段（按 kind）。
 *
 * 存在的理由只有一个：「完成 N / M 个阶段」里的 M 必须来自这份集合。
 * 拿事件条数当分母时，一个阶段推三条事件就会显示成「完成 3 / 6」而实际只
 * 走了两步——数字看着在动，用户却对不上它指的是什么（审查 P2-03）。
 *
 * **与后端的 stage 常量逐条对应**（`startup_run` / `precheck` /
 * `operation_run` 各自那组）。这里多写一份是因为「M」是**用户看到的承诺**，
 * 后端那份是「实际会推的」；两者不一致时该改的是这里——M 少一个会让
 * 永远到不了 100%，多一个会让永远差一步。
 */
export const STAGE_SEQUENCES = {
  startup: [
    'resolve-instance',
    'detect-node',
    'resolve-pnpm',
    'prepare-wiring',
    'spawn-kernel',
    'wait-ready',
    'health-check',
    'record-startup-ok',
  ],
  'plugin-precheck': [
    'sandbox-create',
    'baseline',
    'install-candidate',
    'probe-candidate',
    'report',
  ],
  restore: ['prepare', 'apply', 'verify', 'backup'],
  bisect: ['select', 'probe', 'conclude'],
};

/**
 * 「启动时内核已在运行」的幂等路径：不派生内核、不等待端口、不备接线，
 * 只在最后补一条「本次未重复启动」。
 *
 * 它与**全新启动**是两条长度不同的路径。拿同一条 8 阶段序列当分母，
 * 每一次正常启动都会显示「完成 7 / 8」——而那条记录其实是 `success`
 * （2026-10-18 实机截图：用户把 7/8 读成了「有一阶段没起来」）。
 */
const STARTUP_STAGES_ALREADY_RUNNING = [
  'resolve-instance',
  'detect-node',
  'resolve-pnpm',
  'health-check',
  'record-startup-ok',
];

/**
 * 这次启动实际应当经过的阶段。
 *
 * `health-check` 在序列里是**条件阶段**：全新启动不会走它，它只出现在
 * 「启动时内核已在运行」（`WatchPhase::AlreadyRunning`），以及派生之后
 * 撞上环境类失败的那次重试里。所以：
 *
 * - 没派生内核却有 `health-check` ⇒ 幂等启动，按 5 个阶段算；
 * - 其余情况按 7 个阶段算（`health-check` 真出现了才把它加回分母——那说明
 *   这条时间线上确实走到了它，失败计数会单独标出来）。
 */
function startupStageSequence(seen) {
  const hasHealthCheck = seen.has('health-check');
  if (hasHealthCheck && !seen.has('spawn-kernel')) return STARTUP_STAGES_ALREADY_RUNNING;
  return hasHealthCheck
    ? STAGE_SEQUENCES.startup
    : STAGE_SEQUENCES.startup.filter((stage) => stage !== 'health-check');
}

/**
 * 阶段进度。
 *
 * `done` 只数**真正走到过**的阶段（出现过任一事件即算），`failed` 单列出来
 * ——把失败也算进「完成」会让「完成 6 / 6」与一个失败结论同时出现。
 * 未知 kind 退回按事件里出现过的 distinct stage 统计，`total` 为实际发生
 * 过的数量：不知道序列时不编一个分母。
 *
 * **startup 的分母按本次实际路径算**（全新启动 7 个 / 幂等启动 5 个，见
 * [`startupStageSequence`]），不再固定 8——否则每一次正常启动都显示「7 / 8」。
 */
export function stageProgress(kind, events) {
  const list = Array.isArray(events) ? events : [];
  const seen = new Set(list.map((event) => String(event?.stage ?? '')));
  // 启动的两条路径长度不同（见 `startupStageSequence`），分母必须按本次
  // 实际走的那条算；其余 kind 的序列是固定的。
  const sequence = kind === 'startup' ? startupStageSequence(seen) : STAGE_SEQUENCES[kind];
  if (!sequence) {
    return { total: seen.size, done: seen.size, failed: 0, running: 0, pending: 0 };
  }
  // 序列里没列过的 stage（新版新增、旧壳未知）**不计入分母**，但也别让它
  // 从「完成」里消失：多一个分子会显示成 7/6。
  const total = sequence.length;
  const done = sequence.filter((stage) => seen.has(stage)).length;
  const failed = list.filter((event) => String(event?.status) === 'failure').length;
  const running = sequence.filter(
    (stage) => list.some((event) => String(event?.stage) === stage && event.status === 'running')
  ).length;
  return { total, done, failed, running, pending: Math.max(0, total - done) };
}

/** 阶段中文名；未知阶段显式说明它是什么值，便于定位新版行为。 */
export function stageLabel(stage) {
  const key = String(stage ?? '');
  return STAGE_LABELS[key] || (key ? `未知阶段（${key}）` : '未知阶段');
}

/**
 * 状态 → 展示元数据。
 *
 * `inconclusive` 刻意不叫「失败」：它表示证据不足（基线就没起来、
 * 日志没写成），把它画成失败会让用户去处置无辜的插件。
 */
export function statusMeta(status) {
  const key = String(status ?? '');
  if (STATUS_META[key]) return { ...STATUS_META[key], raw: key };
  return { label: key ? `未知状态（${key}）` : '未知状态', tone: 'unknown', raw: key };
}

/** 归因中文名；空值返回空串（调用方自行决定显示什么）。 */
export function causeLabel(cause) {
  const key = String(cause ?? '');
  if (!key) return '';
  return CAUSE_LABELS[key] || `未知原因（${key}）`;
}

/** 运行类型 → 标题。 */
export function kindLabel(kind) {
  const key = String(kind ?? '');
  return KIND_LABELS[key] || (key ? `运行记录（${key}）` : '运行记录');
}

/** 耗时（毫秒）→ 「12.4 秒」/「340 毫秒」。 */
export function durationLabel(ms) {
  const value = Number(ms);
  if (!Number.isFinite(value) || value <= 0) return '';
  if (value < 1000) return `${Math.round(value)} 毫秒`;
  return `${(value / 1000).toFixed(1)} 秒`;
}

/**
 * 这条记录是否已经过期到「结论只代表当时」，过期时给出那句提醒。
 *
 * 只对**已结束且不成功**的记录说：还在跑的记录谈不上过期（那是在进行时），
 * 昨天成功的启动也不该让用户今天就觉得要重跑。十分钟为界——短于它用户多半
 * 正盯着页面，长于它他多半已经忘了自己点过什么。
 */
const STALE_RUN_MS = 10 * 60 * 1000;

export function runAgeLabel(run) {
  return relativeTimeLabel(run?.startedAtMs);
}

export function staleRunHint(run) {
  const status = String(run?.status ?? '');
  const ended = status === 'failure' || status === 'inconclusive' || status === 'warning';
  const started = Number(run?.startedAtMs || 0);
  if (!ended || !Number.isFinite(started) || started <= 0) return '';
  if (Date.now() - started < STALE_RUN_MS) return '';
  return `这是 ${runAgeLabel(run)}那次运行的结果，不代表当前状态。重新检查一次可查看最新结果。`;
}

/**
 * 归因 → 用户下一步能做什么。
 *
 * 这段是「失败归因」这一层存在的意义：不给出下一步的失败提示，用户只能
 * 去翻日志或重装。文案只说证据支持的事——二分 / 归因结果是「当前证据
 * 指向」，不是「根因」。
 */
export function nextStepFor(run) {
  const status = String(run?.status ?? '');
  const cause = String(run?.cause ?? '');
  if (status === 'success') return '';
  if (status === 'inconclusive') {
    return '信息不足，暂时无法判断失败原因。请先打开完整日志查看现场；如果日志也不完整，重启一次工作台会生成新的记录。';
  }
  if (status === 'canceled') return '你中止了这次操作，可以随时重试。';
  if (cause === 'environment') {
    return '端口被占用时请到「设置」页更换端口，或先结束占用进程；权限与磁盘问题请检查数据目录是否可写、磁盘空间是否充足。';
  }
  if (cause === 'plugin') {
    return '问题可能与插件有关。请打开故障说明逐个查看可疑插件的处理方式，或用「插件安全检查」单独测试。';
  }
  if (cause === 'kernel') {
    return '问题可能与当前版本有关。可在「内核版本」页切换到其他已安装版本，或重新安装当前版本。';
  }
  if (cause === 'frontend') {
    return '问题可能出在工作台界面。先关闭并重新打开工作台窗口；如果反复出现，请打开完整日志并连同报错信息一起反馈。';
  }
  if (cause === 'skill') {
    return '问题可能与技能有关。可在「技能」页逐个停用后重启工作台确认。';
  }
  if (cause === 'crash') {
    return '内核进程在运行中意外退出。请先重新启动工作台；若反复出现，请打开完整日志查看退出前的记录，并尝试在「内核版本」页切换其他版本。';
  }
  return '暂时无法确定原因。请打开完整日志查看详细信息，再决定切换版本、更换端口还是恢复配置。';
}

/** 证据路径 → 折叠 home 后的显示文本。 */
export function evidenceLabel(path) {
  const value = String(path ?? '');
  return value ? tildePath(value) : '';
}

/**
 * 找出时间线上第一个失败阶段。
 *
 * 启动诊断默认只展开它：默认全开会把 6 个阶段的说明一次性推下去，
 * 用户反而找不到出问题的那一行。
 */
export function firstFailedEvent(events) {
  const list = Array.isArray(events) ? events : [];
  for (const event of list) {
    if (String(event?.status) === 'failure') return event;
  }
  return null;
}

/** 时间线按 seq 排序后的副本。**绝不按字符串排**：`seq` 是数字，
 * 字符串排序会把 10 排到 2 前面。 */
export function sortedBySeq(events) {
  return (Array.isArray(events) ? events.slice() : []).sort(
    (a, b) => Number(a?.seq ?? 0) - Number(b?.seq ?? 0)
  );
}

/**
 * 折叠被终态取代的「进行中」事件。
 *
 * 每个阶段都是先推一条 `running`、再推一条终态（`startup_run` /
 * `precheck` / `operation_run` 三处都是这个形状）。全部渲染出去，同一个阶段
 * 就占两行，其中一行**永远**显示「进行中」——哪怕这次运行早已结束。摘要写着
 * 「已完成」、时间线里却转着四个圈，两边自相矛盾，而用户没法判断该信哪个。
 *
 * **为什么是删掉一行，而不是把文案改成「已开始」**：那条 `running` 上的
 * `durationMs` 是「距上一条事件的间隔」而不是本阶段耗时（`run.rs` 的 `push`
 * 就是这么算的）。留着这行就必然挂着一个错义的秒数——截图里「2. 建立环境
 * 基线 · 进行中 332 毫秒」就是这个错数，它量的是上一阶段尾巴，不是基线。
 * 终态那条紧邻它，它的间隔恰好等于本阶段真实耗时，所以删掉顺带把行数对齐
 * `STAGE_SEQUENCES` 的阶段数：之前 5 个阶段占 8 行，顶部「完成 5 / 5」的分母
 * 与时间线对不上号。
 *
 * 只在**同 stage 且同 attempt** 内判定：看护重试会往同一个 `retry` 阶段推
 * 好几轮，必须按轮次分别结算，跨轮折叠会把「第一次尝试开始了但没结论」抹掉。
 * 没有后续终态的 `running` 一律保留——进程被杀时记录就停在进行中，那是真·
 * 进行中（显示成什么该由运行的状态决定，不在这里编）。
 */
export function collapseSupersededRunning(events) {
  const list = sortedBySeq(events);
  // `seq` 的先后是判定的**一半**：一个阶段已经收尾之后又推出一条「开始」
  // （报告阶段先出结论、后补一次收尾就是这样），它没有被谁取代，不能拿
  // 前面那条早已过去的终态来顶替。
  const settled = (event, other) =>
    Number(other?.seq ?? 0) > Number(event?.seq ?? 0) &&
    String(other?.status) !== 'running' &&
    String(other?.stage ?? '') === String(event?.stage ?? '') &&
    String(other?.attempt ?? '') === String(event?.attempt ?? '');
  return list.filter((event) => !list.some((other) => settled(event, other)));
}