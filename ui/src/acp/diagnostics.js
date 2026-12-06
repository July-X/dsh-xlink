// ACP 设置页的五项环境检查：只读 acp_status 已有字段，不新增状态源。
// 状态卡的全部 / 待处理判定与「第一项问题」都在这里算，组件只负责渲染与
// 调用既有动作（CLI 检测、选择 CLI、打开工作台、内核版本页、授权区）。
import { computed, ref, watch } from 'vue';
import { tildePath } from '../shell/labels.js';

/// 授权列表的显示名取路径最后一段；完整 key 留在 title 里，移除时仍用原 key。
export function approvedProjectName(project) {
  const text = String(project ?? '');
  const segments = text.split(/[\\/]+/).filter(Boolean);
  return segments.length ? segments[segments.length - 1] : text;
}

export const ACP_DIAGNOSTIC_STATUS_LABELS = Object.freeze({
  pass: '通过',
  warning: '警告',
  fail: '失败',
  loading: '检测中',
});

/// 最近一次失败只展示粗分类；机器码来自 acp_status.lastFailure.kind。
export const ACP_FAILURE_KIND_LABELS = Object.freeze({
  connection: '连接中断',
  login: '登录失效',
  quota: '额度用尽',
  rate_limit: '请求受限',
  content_refused: '内容被拒绝',
  other: '其他错误',
});

/// CLI 版本只做展示，不设最低版本门槛：是否能连由 ACP v1 握手结果决定。
/// `verified` 是本项目实际完成过握手 / 部分实机验证的版本，不是允许区间。
export const ACP_CLI_SUPPORT = Object.freeze({
  range: '未设最低版本',
  verified: '1.5.21–1.5.24',
});

function cliSupportDetail() {
  return `支持区间：${ACP_CLI_SUPPORT.range}；已在 ${ACP_CLI_SUPPORT.verified} 完成握手 / 部分实机验证。`
    + '不按版本号拒绝，能否使用以本次握手为准。';
}

function withCliSupport(detail = '') {
  const text = String(detail || '').trim();
  return text ? `${text} ${cliSupportDetail()}` : cliSupportDetail();
}

function formatFailureTime(at) {
  const seconds = Number(at);
  if (!Number.isFinite(seconds) || seconds <= 0) return '';
  const date = new Date(seconds * 1000);
  if (Number.isNaN(date.getTime())) return '';
  const pad = (value) => String(value).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`
    + ` ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/// 登录结论来自最近一次连接验证，时间按本地时区显示为「12月6日 18:20」。
function formatLoginVerifiedAt(at) {
  const seconds = Number(at);
  if (!Number.isFinite(seconds) || seconds <= 0) return '';
  const date = new Date(seconds * 1000);
  if (Number.isNaN(date.getTime())) return '';
  const pad = (value) => String(value).padStart(2, '0');
  return `${date.getMonth() + 1}月${date.getDate()}日`
    + ` ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/// 没有可识别分类或时间时返回 null，诊断卡保持现状，不伪造「最近失败」。
export function describeAcpLastFailure(value) {
  if (!value || typeof value !== 'object') return null;
  const kind = typeof value.kind === 'string' ? value.kind.trim() : '';
  if (!kind) return null;
  const label = ACP_FAILURE_KIND_LABELS[kind];
  if (!label) return null;
  return { kind, label, timeText: formatFailureTime(value.at) };
}

const ACTION_LABELS = Object.freeze({
  retry: '重试',
  check: '重新检测',
  confirm: '确认路径',
  chooseCli: '选择 CLI',
  login: '打开工作台完成登录',
  projects: '查看授权项目',
});

function action(id, label = ACTION_LABELS[id]) {
  return { id, label };
}

function check(key, label, status, summary, detail = '', actions = [], extra = {}) {
  return { key, label, status, summary, detail, actions, ...extra };
}

function loadingChecks() {
  return [
    check('cliPath', 'CLI 路径', 'loading', '正在读取…'),
    check('cliVersion', 'CLI 版本', 'loading', '正在读取…'),
    check('login', '登录状态', 'loading', '正在读取…'),
    check('kernel', '内核兼容', 'loading', '正在读取…'),
    check('projects', '授权项目', 'loading', '正在读取…'),
  ];
}

function cliPathCheck(status) {
  const { state, cliPath, candidatePath, detail } = status;
  if (candidatePath) {
    return check(
      'cliPath',
      'CLI 路径',
      'warning',
      '发现候选 CLI，待确认',
      tildePath(candidatePath),
      [action('check', ACTION_LABELS.confirm), action('chooseCli')],
    );
  }
  if (!cliPath) {
    return check(
      'cliPath',
      'CLI 路径',
      'fail',
      '未检测到 Antigravity CLI',
      detail || '安装官方 CLI 后重新检测，或手动选择可执行文件。',
      [action('check'), action('chooseCli')],
    );
  }
  if (state === 'unchecked') {
    return check(
      'cliPath',
      'CLI 路径',
      'warning',
      '已保存路径，待检测',
      tildePath(cliPath),
      [action('check'), action('chooseCli')],
    );
  }
  if (state === 'incompatible') {
    return check(
      'cliPath',
      'CLI 路径',
      'fail',
      'CLI 握手不兼容',
      detail || '重新检测或更换 Google 官方 CLI 后重试。',
      [action('check'), action('chooseCli')],
    );
  }
  if (state === 'missing') {
    return check(
      'cliPath',
      'CLI 路径',
      'fail',
      '已保存的 CLI 路径不可用',
      tildePath(cliPath),
      [action('check'), action('chooseCli')],
    );
  }
  if (state === 'detected') {
    return check(
      'cliPath',
      'CLI 路径',
      'warning',
      '发现候选 CLI，待确认',
      tildePath(candidatePath || cliPath),
      [action('check', ACTION_LABELS.confirm), action('chooseCli')],
    );
  }
  return check(
    'cliPath',
    'CLI 路径',
    'pass',
    'CLI 已连接',
    tildePath(cliPath),
    [action('check'), action('chooseCli')],
  );
}

function cliVersionCheck(status) {
  const version = String(status.cliVersion || '').trim();
  // 版本号来自后端保存的配置；只有本次握手就绪才算通过。路径失效、候选待确认
  // 或握手失败时，旧版本号不能把这一项染成绿色。
  if (status.state === 'ready') {
    if (version) {
      return check('cliVersion', 'CLI 版本', 'pass', version, withCliSupport());
    }
    return check(
      'cliVersion',
      'CLI 版本',
      'warning',
      '已连接，但未读取到版本号',
      withCliSupport('重新检测后会再次尝试读取 CLI 版本。'),
    );
  }
  if (status.candidatePath || status.state === 'detected') {
    return check(
      'cliVersion',
      'CLI 版本',
      'warning',
      '确认 CLI 后可读取版本',
      withCliSupport(
        version
          ? `后端记录的版本是 ${version}；确认并检测后会以实际 CLI 为准。`
          : '候选路径尚未确认；确认并检测后会显示版本号。',
      ),
    );
  }
  if (status.state === 'incompatible') {
    return check(
      'cliVersion',
      'CLI 版本',
      'warning',
      '握手失败，版本未通过检测',
      withCliSupport(version
        ? `后端记录的版本是 ${version}，但本次握手未通过。`
        : '本次握手失败，未能读取 CLI 版本。'),
    );
  }
  if (status.state === 'missing') {
    return check(
      'cliVersion',
      'CLI 版本',
      'warning',
      'CLI 路径失效，未读取版本',
      withCliSupport(version ? `后端保留了 ${version}，当前路径不可用。` : '当前没有可用的 CLI 路径。'),
    );
  }
  if (status.state === 'unchecked') {
    return check(
      'cliVersion',
      'CLI 版本',
      'warning',
      '已保存路径，待检测版本',
      withCliSupport(version
        ? `上次记录的版本是 ${version}；重新检测后确认。`
        : '重新检测后会显示 CLI 版本。'),
    );
  }
  if (version) {
    return check(
      'cliVersion',
      'CLI 版本',
      'warning',
      '版本未通过本次检测',
      withCliSupport(`后端记录了 ${version}，请重新检测确认。`),
    );
  }
  return check(
    'cliVersion',
    'CLI 版本',
    'warning',
    '检测到 CLI 后显示版本',
    withCliSupport('当前没有可用的 CLI 路径。'),
  );
}

function loginCheck(status) {
  if (status.loginState === 'signed_in') {
    const verifiedAt = formatLoginVerifiedAt(status.loginVerifiedAt);
    return check(
      'login',
      '登录状态',
      'pass',
      '已登录',
      verifiedAt ? `上次验证：${verifiedAt}` : '',
    );
  }
  // 登录后卡片不会自动重读状态，两个未通过分支都补一个手动「重新检测」出口。
  if (status.loginState === 'needs_login') {
    return check(
      'login',
      '登录状态',
      'fail',
      '需要登录',
      '登录由官方 agy 管理；需先启动工作台，在模型菜单选择 Gemini 时会引导完成登录。',
      [action('login'), action('check')],
    );
  }
  return check(
    'login',
    '登录状态',
    'warning',
    '登录状态待验证',
    '还没有成功连接记录；启动工作台并完成一次 Gemini 连接后，这里会记住登录结果。',
    [action('login'), action('check')],
  );
}

// InstanceRecord 没有 rename_all，线上字段就是 snake_case 的 kernel_version。
// 这里显式解构，避免通用 IPC 字段判据把它误认成 camelCase DTO 的同名字段。
function instanceKernelVersion(record) {
  const { kernel_version: version = '' } = record || {};
  return String(version).trim();
}

function instanceLabel(item) {
  const record = item && typeof item.record === 'object' ? item.record : null;
  if (!record) return '';
  if (record.kernel_family && record.kernel_family !== 'dsh') return '';
  return String(record.label || record.id || '').trim();
}

/// 诊断卡只列本机已安装、且与接线使用同一份能力预检通过的版本。
/// 实例名来自既有 list_instances 结果，用来告诉用户哪个实例正指向该版本；
/// 切换动作仍走「内核版本」页同一条 activate_version 流程。
export function compatibleKernelVersions(status, instances = []) {
  const instanceNames = new Map();
  for (const item of Array.isArray(instances) ? instances : []) {
    const version = instanceKernelVersion(item?.record);
    const label = instanceLabel(item);
    if (!version || !label) continue;
    if (!instanceNames.has(version)) instanceNames.set(version, []);
    instanceNames.get(version).push(label);
  }
  const seen = new Set();
  const versions = Array.isArray(status?.kernelVersions) ? status.kernelVersions : [];
  return versions
    .filter((item) => item && item.compatible === true && String(item.version || '').trim())
    .map((item) => {
      const version = String(item.version).trim();
      return {
        version,
        active: item.active === true,
        instances: instanceNames.get(version) || [],
      };
    })
    .filter((item) => {
      if (seen.has(item.version)) return false;
      seen.add(item.version);
      return true;
    });
}

function kernelCheck(status, instances) {
  if (status.kernelCompatible) {
    return check(
      'kernel',
      '内核兼容',
      'pass',
      '兼容',
      status.kernelVersion ? `当前 DSH 内核 ${status.kernelVersion} 支持 Gemini。` : '当前 DSH 内核支持 Gemini。',
    );
  }
  const summary = status.kernelCompatibilityCode === 'version_too_old'
    ? '内核版本过旧'
    : status.kernelCompatibilityCode === 'capability_missing'
      ? '内核能力缺失'
      : '暂无法确认兼容性';
  const reason = String(status.kernelCompatibilityReason || '').trim()
    || '当前 DSH 内核不满足 Gemini 的接线条件。';
  const candidates = compatibleKernelVersions(status, instances);
  const minimum = String(status.kernelMinVersion || '').trim();
  const detail = candidates.length
    ? `${reason} 下方列出本机已安装且通过预检的版本。`
    : `${reason} 本机没有已安装的兼容版本，请到「内核版本」页安装`
      + `${minimum ? ` ${minimum} 或更高版本` : '兼容版本'}。`;
  return check(
    'kernel',
    '内核兼容',
    'fail',
    summary,
    detail,
    [action('kernel', candidates.length ? '内核版本页' : '升级内核')],
    { candidates },
  );
}

function projectsCheck(status) {
  const count = Array.isArray(status.approvedProjects) ? status.approvedProjects.length : 0;
  if (count > 0) {
    return check(
      'projects',
      '授权项目',
      'pass',
      `${count} 个项目已授权`,
      '',
      [action('projects')],
    );
  }
  return check(
    'projects',
    '授权项目',
    'warning',
    '尚未记住授权项目',
    '首次在工作台选择项目时会请求授权；选择「允许并记住」后即可在这里查看。',
    [action('projects')],
  );
}

function summarize(checks, headline = '') {
  const issueCount = checks.filter((item) => item.status === 'fail' || item.status === 'warning').length;
  const allReady = checks.every((item) => item.status === 'pass');
  const loading = checks.every((item) => item.status === 'loading');
  // 先报失败：warning 可能只是「待验证」，不该盖住真正的阻塞项。
  const firstIssue = checks.find((item) => item.status === 'fail')
    || checks.find((item) => item.status === 'warning');
  return {
    checks,
    allReady,
    issueCount,
    firstIssueKey: firstIssue ? firstIssue.key : '',
    headline: headline || (allReady ? '全部就绪' : loading ? '正在检测…' : `${issueCount} 项待处理`),
  };
}

export function buildAcpDiagnostics({ status = null, statusError = '', instances = [] } = {}) {
  if (statusError) {
    return {
      ...summarize([
        check('cliPath', 'CLI 路径', 'fail', '状态读取失败', statusError, [action('retry'), action('chooseCli')]),
        check('cliVersion', 'CLI 版本', 'warning', '暂不可读取', '恢复状态读取后会显示已检测到的版本。'),
        check('login', '登录状态', 'warning', '暂不可读取', '恢复状态读取后会显示登录结果。'),
        check('kernel', '内核兼容', 'warning', '暂不可读取', '恢复状态读取后会显示内核兼容结果。'),
        check('projects', '授权项目', 'warning', '暂不可读取', '恢复状态读取后会显示授权数量。'),
      ], '状态读取失败'),
      lastFailure: null,
    };
  }
  if (!status || typeof status !== 'object') {
    return { ...summarize(loadingChecks()), lastFailure: null };
  }
  return {
    ...summarize([
      cliPathCheck(status),
      cliVersionCheck(status),
      loginCheck(status),
      kernelCheck(status, instances),
      projectsCheck(status),
    ]),
    lastFailure: describeAcpLastFailure(status.lastFailure),
  };
}

export function useAcpDiagnostics(
  statusSource,
  statusErrorSource = () => '',
  instancesSource = () => [],
) {
  const open = ref(false);
  const model = computed(() => buildAcpDiagnostics({
    status: statusSource(),
    statusError: statusErrorSource(),
    instances: instancesSource(),
  }));
  // 默认收起；一出现待处理项就展开。问题全部解除后跟着收起，用户手动展开
  // 全部就绪的明细不受影响（firstIssueKey 没有变化时 watcher 不会运行）。
  watch(
    () => model.value.firstIssueKey,
    (key, previous) => {
      if (key) open.value = true;
      else if (previous) open.value = false;
    },
    { immediate: true, flush: 'sync' },
  );
  return { open, model };
}
