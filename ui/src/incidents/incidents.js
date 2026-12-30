import { tildePath } from '../shell/labels.js';

// 启动容错事故的归因口径（共享层）。
//
// Rust 侧 `guard.rs` 为每次启动失败产出 `cause`：`plugin` / `kernel` / `frontend` /
// `env` / `unknown`。概览页横幅与事故弹层都要把同一个 cause 渲染成标题、判断标签和
// 「下一步去哪个面板」，这张表此前在 `OverviewPanel.vue` 与 `IncidentModal.vue`
// 各写了一份——于是两边各漏了一次 `env`：后端已经给出明确的环境原因（端口被占用、
// 权限、磁盘），前端却回落到「暂未能归因」，把用户引向插件与内核重装，正好抵消了
// guard 侧 P2-3/P2-4 的文案修复。口径收在这里，新增 cause 只需要改一处。

/// 已知归因。未知值按证据回退，最后落到 `unknown`。
const KNOWN_CAUSES = ['plugin', 'kernel', 'kernel-boot', 'frontend', 'env', 'crash', 'unknown'];

const TITLES = {
  plugin: '工作台异常：疑似插件冲突',
  kernel: '工作台异常：疑似内核组件异常',
  'kernel-boot': '工作台异常：组件初始化顺序异常',
  frontend: '工作台异常：工作台前端资源异常',
  env: '工作台异常：本地运行环境异常',
  crash: '工作台内核意外退出',
  unknown: '工作台异常：暂未定位到具体原因',
};

const CAUSE_LABELS = {
  plugin: '原因判断：疑似插件引起',
  kernel: '原因判断：疑似内核组件引起',
  'kernel-boot': '原因判断：组件初始化尚未就绪（非插件问题）',
  frontend: '原因判断：前端页面资源加载异常（暂未定位到具体插件）',
  env: '原因判断：本地运行环境问题（未修改插件配置）',
  crash: '原因判断：内核进程在运行中意外退出',
  unknown: '原因判断：暂未定位到具体原因',
};

/// 事故的归因。缺字段时按嫌疑对象回退，避免老记录（无 `cause`）显示成空白。
export function incidentCause(value) {
  if (!value) return '';
  if (KNOWN_CAUSES.includes(value.cause)) return value.cause;
  const suspects = value.suspects || [];
  if (suspects.some((suspect) => suspect.kind === 'plugin')) return 'plugin';
  if (suspects.some((suspect) => suspect.kind === 'kernel')) return 'kernel';
  return 'unknown';
}

/// 事故关联的**启动运行记录 id**。没有就返回空串。
///
/// 只有**启动期事故**才有：guard 在启动记录收尾时把那次运行的 id 写回事故；
/// 运行期事故（页面自检上报的那一类）没有对应的启动记录。两处的「查看启动
/// 诊断」入口都必须用它门控——没有关联记录时打开的是「最近一条启动」，那可能
/// 是另一次**成功**的启动，用户会把两件事读成一件（2026-10-18 实机截图：事故
/// 面板旁边摆着一条 `success` 的时间线）。
///
/// **字段名是后端 `Incident` 的线上名 `runId`**（后端只给这一个字段加了
/// camelCase 别名，其余字段仍是既有的 snake_case 落盘契约）。取值只认字符串：
/// 缺失 / 类型不对时一律当没有，别让 `[object Object]` 变成一次查询。
export function incidentRunId(value) {
  const id = value && value.runId;
  return typeof id === 'string' ? id : '';
}

export function incidentTitle(value) {
  if (!value) return '工作台异常';
  if (value.recovered) return '已在安全模式下启动工作台';
  return TITLES[incidentCause(value)] || TITLES.unknown;
}

export function incidentCauseLabel(value) {
  return CAUSE_LABELS[incidentCause(value)] || CAUSE_LABELS.unknown;
}

/// 概览页横幅的标题。前端异常不弹模态框，横幅是它唯一的入口，所以单独一句。
export function incidentBannerTitle(value) {
  const cause = incidentCause(value);
  // 装配未就绪是唯一一种页面会自愈的：工作台正在自动重载，横幅只说明发生过。
  if ((value && value.health && value.health.kind) === 'slot-assembly') return '页面检查：界面模块正在重新加载（已自动恢复）';
  if (cause === 'frontend') return '页面检查：界面出现异常（页面可正常使用）';
  if (cause === 'env') return '工作台启动失败：本地运行环境异常';
  if (cause === 'crash') return '工作台内核意外退出';
  return '安全恢复已生效';
}

/// 启动失败的结构化定位信息（稳定原因代码 + 阶段）。旧事故没有这两个字段时返回空串。
export function incidentFailureDetail(value) {
  const parts = [];
  const stage = value && typeof value.failure_stage === 'string' ? value.failure_stage.trim() : '';
  const code = value && typeof value.reason_code === 'string' ? value.reason_code.trim() : '';
  if (stage) parts.push(`阶段：${stage}`);
  if (code) parts.push(`原因代码：${code}`);
  return parts.join(' · ');
}

/// 事故的「下一步」该去哪个面板：插件问题（或确有被隔离的插件）→ 插件页；
/// 环境问题 → 设置页（端口 / 数据目录都在那里）；其余 → 内核版本页。
export function incidentDestination(value, quarantinedCount = 0) {
  const cause = incidentCause(value);
  if (cause === 'plugin' || quarantinedCount > 0) return 'plugins';
  if (cause === 'env') return 'settings';
  return 'versions';
}

export function incidentDestinationLabel(destination) {
  if (destination === 'plugins') return '前往插件页';
  if (destination === 'settings') return '前往设置页';
  return '前往内核版本页';
}

/// `PriorCrash.at` 是 Unix 秒；按现有失败时间口径显示本地 `YYYY-MM-DD HH:MM`。
function priorCrashTimeText(at) {
  const seconds = Number(at);
  if (!Number.isFinite(seconds) || seconds <= 0) return '';
  const date = new Date(seconds * 1000);
  if (Number.isNaN(date.getTime())) return '';
  const pad = (value) => String(value).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/// 失败事故携带的上一轮崩溃摘要（`Incident.prior_crash`）。失败事故展示时
/// 必须把这份摘要真的渲染出来（含发生时间与日志路径，与证据字段同一展示
/// 口径），否则 pending 崩溃摘要在连续失败中只剩 JSON 字段。
export function incidentPriorCrashText(value) {
  const prior = value && value.prior_crash;
  if (!prior || typeof prior !== 'object') return '';
  const parts = [];
  const message = typeof prior.message === 'string' ? prior.message.trim() : '';
  if (message) parts.push(message);
  const meta = [];
  const time = priorCrashTimeText(prior.at);
  if (time) meta.push(`时间：${time}`);
  const stage = typeof prior.failure_stage === 'string' ? prior.failure_stage.trim() : '';
  const code = typeof prior.reason_code === 'string' ? prior.reason_code.trim() : '';
  if (stage) meta.push(`阶段：${stage}`);
  if (code) meta.push(`原因代码：${code}`);
  const logPath = typeof prior.log_path === 'string' ? prior.log_path.trim() : '';
  if (logPath) meta.push(`日志：${tildePath(logPath)}`);
  if (meta.length) parts.push(meta.join(' · '));
  return parts.join('；');
}

/// 自检类型的可读名。`health.kind` 是后端契约字面量，直接印在面板上等于把契约
/// 丢给用户读；未知值原样透出，后端加了新类型也不至于显示成空白。
const HEALTH_KIND_LABELS = {
  blank: '页面空白（未显示内容）',
  'runtime-error': '运行时错误',
  'unhandled-rejection': '未捕获的异步异常',
  'bundle-load-failure': '前端界面资源加载失败',
  'slot-assembly': '界面模块未就绪（页面已自动刷新恢复）',
};

export function incidentHealthKindLabel(kind) {
  const key = String(kind || '').trim();
  if (!key) return '';
  return HEALTH_KIND_LABELS[key] || key;
}

/// 从文本里抽出内核客户端模块路由里的包名，两种形态都认（与 Rust 侧
/// `bundle_member` 的锚定规则同源）：`/plugins/??<包名>/client.js,…&rev=…` 的
/// **多成员**组合，与 `/plugins/<包名>/client.<chunk>.js?rev=…` 的**单资源**。
///
/// 这不是归因——多成员组合里的帧属于整批脚本，按成员逐个匹配会把旁观者写进隔离
/// 清单（`guard.rs` 的 `is_ambiguous_combo_line` 因此拒绝）。它的用处是**给人看**：
/// 「组合路由共 57 个成员」没人能定位，把包名列出来一眼就知道多了谁、少了谁。
export function bundleRouteMembers(text) {
  const source = String(text || '');
  if (!source) return [];
  const found = new Set();
  const scan = (pattern, split) => {
    let matched = pattern.exec(source);
    while (matched) {
      for (const part of split(matched[1])) {
        const at = part.indexOf('/client');
        if (at > 0) found.add(part.slice(0, at));
      }
      matched = pattern.exec(source);
    }
  };
  scan(/\/plugins\/\?\?([^&\s"'()]+)/g, (value) => value.split(','));
  scan(/\/plugins\/([^?&\s"'()]+?\/client\.[A-Za-z0-9._-]*\.js)/g, (value) => [value]);
  return [...found];
}

/// 把一份自检证据拆成带标签的分段。此前面板把类型 / 消息 / 堆栈 / 页面拼成一个大
/// `<pre>`，组合路由那种一行几十个包名的地址挤在里面谁也读不出来；分段后最有用
/// 的那几项单独一行，其余原样保留，不丢任何原始信息。
export function incidentHealthSections(health) {
  if (!health) return [];
  const sections = [];
  const kind = incidentHealthKindLabel(health.kind);
  if (kind) sections.push({ label: '类型', text: kind });
  const members = bundleRouteMembers(`${health.message || ''}\n${health.stack || ''}`);
  if (members.length) sections.push({ label: `涉及插件模块（${members.length} 个）`, text: '', members });
  const message = String(health.message || '').trim();
  const stack = String(health.stack || '').trim();
  // bundle 加载失败时消息是「前缀 + 那个地址」，地址已单列成一节、证据里也原样
  // 在——按「包含」而非「相等」去重，否则带前缀的那份会把重复项漏出去。
  if (message && !(stack && message.includes(stack))) sections.push({ label: '错误信息', text: message });
  if (stack) sections.push({ label: '详细堆栈', text: stack });
  const page = String(health.page_url || '').trim();
  if (page) sections.push({ label: '页面', text: page });
  return sections;
}

/// 复制用的纯文本证据（分段拼接），让人能整段贴进反馈或工单。
export function incidentHealthPlainText(health) {
  return incidentHealthSections(health)
    .map((section) => (section.members ? `${section.label}：${section.members.join('、')}` : `${section.label}：${section.text}`))
    .join('\n');
}
