// Gemini · Antigravity ACP：状态、会话视图与动作。
// 真相全在 Rust 侧（连接、缓存、权限答复）；这里只镜像视图，并按 generation 丢弃旧连接事件。
import { reactive } from 'vue';
import { invoke, listen } from '../shell/bridge.js';
import { singleFlight } from '../shell/async.js';
import { withLoading } from '../shell/loading.js';
import { formatActionError, toastActionError } from '../shell/notify.js';

// 状态词是三处共用的产品文案（会话状态 / 设置页状态 / 工具进度），只在这里定义一份。
const STATE_LABELS = {
  disabled: '已关闭',
  missing: '未检测到 CLI',
  detected: '已找到 CLI，待确认',
  unchecked: '未检测',
  ready: '可用',
  needs_login: '需登录',
  incompatible: '不兼容',
};

const SESSION_STATUS_LABELS = {
  opening: '连接中',
  idle: '可发送',
  prompting: '回复中',
  awaiting_permission: '待批准',
  stopping: '停止中',
  interrupted: '已中断',
  error: '出错',
  incompatible: '不兼容',
  needs_login: '需登录',
  cached: '本地缓存',
};

const TOOL_STATUS_LABELS = {
  pending: '等待中',
  in_progress: '进行中',
  completed: '已完成',
  failed: '失败',
  cancelled: '已取消',
};

export function acpStateLabel(state) {
  return STATE_LABELS[state] || '未知';
}

export function acpSessionStatusLabel(status) {
  return SESSION_STATUS_LABELS[status] || String(status || '未知');
}

export function acpToolStatusLabel(status) {
  return TOOL_STATUS_LABELS[status] || String(status || '进行中');
}

export const acpStore = reactive({
  status: null,
  statusError: '',
  sessions: [],
  view: null,
  draft: '',
  actionError: '',
});

function describe(prefix, error, nextStep) {
  return formatActionError(prefix, error, nextStep);
}

function applyStatus(raw) {
  if (!raw || typeof raw !== 'object') return null;
  acpStore.status = raw;
  acpStore.sessions = Array.isArray(raw.sessions) ? raw.sessions : [];
  return raw;
}

function mergeSummary(view) {
  if (!view || !view.id) return;
  const next = {
    id: view.id,
    title: view.title || '未命名会话',
    project: view.project || '',
    status: view.status || 'cached',
    cached: !view.live,
  };
  const index = acpStore.sessions.findIndex((session) => session.id === view.id);
  if (index >= 0) acpStore.sessions[index] = { ...acpStore.sessions[index], ...next };
  else acpStore.sessions.unshift(next);
}

function applySessionView(view, { force = false } = {}) {
  if (!view || typeof view !== 'object' || !view.id) return acpStore.view;
  const current = acpStore.view;
  if (!force && current && current.id === view.id && Number(view.generation) < Number(current.generation)) {
    return current;
  }
  if (!current || current.id !== view.id) acpStore.actionError = '';
  acpStore.view = view;
  noteGeneration(view.id, view.generation);
  mergeSummary(view);
  return view;
}

function upsertEntry(view, entry) {
  if (!entry || !entry.id) return;
  const index = view.transcript.findIndex((item) => item.id === entry.id);
  if (index >= 0) view.transcript.splice(index, 1, entry);
  else view.transcript.push(entry);
}

// 每个本地会话见过的最高连接代次：旧连接迟到的事件不能把列表状态改回去。
const lastGeneration = new Map();

function noteGeneration(sessionId, generation) {
  const value = Number(generation) || 0;
  if (value > (lastGeneration.get(sessionId) || 0)) lastGeneration.set(sessionId, value);
}

// 视图本身也要算进来：命令返回的会话视图（打开 / 刷新 / 改配置）不经过事件，
// 只看事件簿的话，随后到达的旧连接事件会被当成新代次放行。
function knownGeneration(sessionId) {
  const current = acpStore.view;
  const inView = current && current.id === sessionId ? Number(current.generation) || 0 : 0;
  return Math.max(lastGeneration.get(sessionId) || 0, inView);
}

function mergeSummaryStatus(sessionId, status, live) {
  const summary = acpStore.sessions.find((session) => session.id === sessionId);
  if (!summary) return;
  summary.status = status;
  summary.cached = !live;
}

// 导出成纯入口是为了能在 node:test 里直接验「旧代次丢弃 / 同 ID 覆盖 / 关闭置灰」，
// 而不必起 Tauri。订阅侧只负责把 listen 的包装层拆掉。
export function applyAcpEvent(payload) {
  if (!payload || typeof payload.sessionId !== 'string') return;
  const current = acpStore.view;
  if (payload.kind === 'closed') {
    if (current && current.id === payload.sessionId) {
      current.live = false;
      current.readOnly = true;
      current.permission = null;
      current.status = 'cached';
      mergeSummary(current);
    } else {
      mergeSummaryStatus(payload.sessionId, 'cached', false);
    }
    return;
  }
  const generation = Number(payload.generation) || 0;
  if (generation && generation < knownGeneration(payload.sessionId)) return;
  if (generation) noteGeneration(payload.sessionId, generation);
  if (payload.kind === 'session' && payload.session) {
    // 只把事件挂到它所属的会话：另一个在跑的会话不能顶掉正在看的视图。
    if (current && current.id === payload.sessionId) applySessionView(payload.session);
    else mergeSummaryStatus(payload.sessionId, payload.session.status, payload.session.live);
    return;
  }
  if (payload.kind === 'entry' && payload.entry && current && current.id === payload.sessionId) {
    upsertEntry(current, payload.entry);
  }
}

function handleEvent(event) {
  applyAcpEvent(event && event.payload ? event.payload : event);
}

// 事件订阅是模块级的：只订一次，返回的 unlisten 随页面生命周期存在，不单独保存。
let subscribed = false;
function subscribe() {
  if (subscribed) return;
  subscribed = true;
  listen('acp-event', handleEvent).catch(() => {
    subscribed = false;
  });
}
subscribe();

export function setDraft(text) {
  acpStore.draft = String(text ?? '');
}

export const loadAcpStatus = singleFlight(() => {
  return withLoading('acpStatus', async () => {
    try {
      const status = await invoke('acp_status');
      acpStore.statusError = '';
      return applyStatus(status);
    } catch (error) {
      acpStore.statusError = describe('读取 Gemini 状态失败', error);
      return null;
    }
  });
});

function checkIfNeeded(status) {
  if (status?.enabled && ['unchecked', 'missing'].includes(status.state)) return check();
}

export async function refreshAcpSettings() {
  await checkIfNeeded(await loadAcpStatus());
}

export async function setEnabled(enabled) {
  const updated = await withLoading('acpEnabled', async () => {
    try {
      applyStatus(await invoke('acp_set_enabled', { enabled }));
      acpStore.statusError = '';
      // 停用会立刻回收全部自有连接，旧视图不再是事实。
      if (!enabled) {
        acpStore.view = null;
        acpStore.actionError = '';
      }
      return true;
    } catch (error) {
      toastActionError(
        enabled ? '启用 Gemini 失败' : '停用 Gemini 失败',
        error,
        '请检查 CLI 路径与文件权限后重试',
      );
      return false;
    }
  });
  if (updated && enabled) await checkIfNeeded(acpStore.status);
  return updated;
}

export function forgetProjects() {
  return withLoading('acpForget', async () => {
    try {
      applyStatus(await invoke('acp_forget_projects'));
      acpStore.statusError = '';
      return true;
    } catch (error) {
      toastActionError('清除已记住的项目失败', error, '可稍后重试；已记住的项目不会被改动');
      return false;
    }
  });
}

export function chooseCliPath() {
  return withLoading('acpChooseCli', async () => {
    try {
      const path = await invoke('acp_pick_cli');
      if (!path) return false;
      applyStatus(await invoke('acp_set_cli_path', { path }));
      acpStore.statusError = '';
      return true;
    } catch (error) {
      toastActionError('选择 CLI 失败', error, '请选择从 Google 官方渠道安装的 agy 可执行文件');
      return false;
    }
  });
}

export function clearCliPath() {
  return withLoading('acpClearCli', async () => {
    try {
      applyStatus(await invoke('acp_set_cli_path', { path: null }));
      acpStore.statusError = '';
      return true;
    } catch (error) {
      toastActionError('清除 CLI 路径失败', error, '可稍后重试；已保存的配置不会被改动');
      return false;
    }
  });
}

export function check(confirmedPath = null) {
  return withLoading('acpCheck', async () => {
    try {
      applyStatus(await invoke('acp_check', { confirmedPath }));
      acpStore.statusError = '';
      return true;
    } catch (error) {
      toastActionError('检测 Antigravity CLI 失败', error, '请确认 CLI 路径有效后重试');
      return false;
    }
  });
}

export function loadSessions() {
  return withLoading('acpSessions', async () => {
    try {
      const sessions = await invoke('acp_list_sessions');
      acpStore.sessions = Array.isArray(sessions) ? sessions : [];
      return acpStore.sessions;
    } catch (error) {
      acpStore.statusError = describe('读取 Gemini 会话列表失败', error);
      return null;
    }
  });
}

export function newSession() {
  return withLoading('acpOpen', async () => {
    acpStore.actionError = '';
    try {
      const project = await invoke('acp_pick_project');
      if (!project) return false;
      const view = await invoke('acp_open_session', { project, sessionId: null });
      applySessionView(view, { force: true });
      acpStore.draft = '';
      return true;
    } catch (error) {
      acpStore.actionError = describe('新建 Gemini 会话失败', error);
      return false;
    }
  });
}

export function resumeSession(id) {
  return withLoading('acpOpen', async () => {
    acpStore.actionError = '';
    try {
      const view = await invoke('acp_open_session', { project: null, sessionId: id });
      applySessionView(view, { force: true });
      return true;
    } catch (error) {
      acpStore.actionError = describe('恢复 Gemini 会话失败', error);
      return false;
    }
  });
}

export function refreshSession(id = acpStore.view?.id) {
  if (!id) return Promise.resolve(null);
  return withLoading('acpRefresh', async () => {
    acpStore.actionError = '';
    try {
      const view = await invoke('acp_session', { sessionId: id });
      if (acpStore.view && acpStore.view.id !== id) return view;
      return applySessionView(view, { force: true });
    } catch (error) {
      acpStore.actionError = describe('读取 Gemini 会话失败', error);
      return null;
    }
  });
}

export function sendPrompt() {
  const view = acpStore.view;
  const text = String(acpStore.draft || '').trim();
  if (!view || !text) return Promise.resolve(false);
  return withLoading('acpPrompt', async () => {
    acpStore.actionError = '';
    try {
      await invoke('acp_prompt', { sessionId: view.id, text });
      // 成功才清草稿：失败时保留输入，用户不必重打。
      if (acpStore.view?.id === view.id) acpStore.draft = '';
      return true;
    } catch (error) {
      acpStore.actionError = describe('发送失败', error, '可停止本轮后重试，或重新连接会话');
      return false;
    }
  });
}

export function stopTurn() {
  const view = acpStore.view;
  if (!view) return Promise.resolve(false);
  return withLoading('acpStop', async () => {
    acpStore.actionError = '';
    try {
      await invoke('acp_stop', { sessionId: view.id });
      return true;
    } catch (error) {
      acpStore.actionError = describe('停止失败', error, '请稍后重试或关闭会话');
      return false;
    }
  });
}

export function answerPermission(decision) {
  const view = acpStore.view;
  const requestId = view?.permission?.requestId;
  if (!view || !requestId) return Promise.resolve(false);
  return withLoading('acpPermission', async () => {
    acpStore.actionError = '';
    try {
      await invoke('acp_answer_permission', { sessionId: view.id, requestId, decision });
      return true;
    } catch (error) {
      acpStore.actionError = describe('答复权限请求失败', error, '请停止本轮后重试');
      return false;
    }
  });
}

export function setConfigOption(configId, value) {
  const view = acpStore.view;
  if (!view || !configId) return Promise.resolve(false);
  return withLoading(`acpConfig:${configId}`, async () => {
    acpStore.actionError = '';
    try {
      const next = await invoke('acp_set_config_option', { sessionId: view.id, configId, value });
      const current = acpStore.view;
      // 只接受没有倒退的视图；失败时显示值仍停在原 currentValue 上，不本地乐观改。
      if (current && current.id === view.id && Number(next.generation) >= Number(current.generation)) {
        applySessionView(next, { force: true });
      }
      return true;
    } catch (error) {
      acpStore.actionError = describe('修改会话配置失败', error, '已保留原值，请稍后重试');
      return false;
    }
  });
}

export function closeSession() {
  const view = acpStore.view;
  if (!view) return Promise.resolve(false);
  return withLoading('acpClose', async () => {
    acpStore.actionError = '';
    try {
      await invoke('acp_close_session', { sessionId: view.id });
      // 关闭保留本地缓存：重新读回来的视图只读，历史仍可翻。
      await refreshSession(view.id);
      return true;
    } catch (error) {
      acpStore.actionError = describe('关闭会话失败', error, '可重试关闭或从列表重新打开');
      return false;
    }
  });
}

export function deleteSession() {
  const view = acpStore.view;
  if (!view) return Promise.resolve(false);
  return withLoading('acpDelete', async () => {
    acpStore.actionError = '';
    try {
      await invoke('acp_delete_session', { sessionId: view.id });
      acpStore.sessions = acpStore.sessions.filter((session) => session.id !== view.id);
      if (acpStore.view?.id === view.id) acpStore.view = null;
      return true;
    } catch (error) {
      acpStore.actionError = describe('删除本地记录失败', error);
      return false;
    }
  });
}
