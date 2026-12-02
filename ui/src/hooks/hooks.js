// Hook 收件箱的共享状态与动作：接收服务设置、接入点管理、事件列表与受控预览。
// 组件只读状态、调动作；与 Rust 的通信只经 bridge。令牌只在创建 / 轮换响应里
// 出现一次，放在 created 里交给对话框显示，关闭即清空，不写进列表或日志。
import { reactive } from 'vue';
import { invoke } from '../shell/bridge.js';
import { toast, toastActionError, toastSuccess } from '../shell/notify.js';
import { withLoading } from '../shell/loading.js';
import { formatBytes } from '../shell/labels.js';

export const INBOX_PAGE_SIZE = 20;

export const hookStore = reactive({
  status: null,
  statusError: '',
  endpoints: [],
  endpointsError: '',
  hasNewMessages: false,
  inbox: {
    items: [],
    total: 0,
    loading: false,
    error: '',
    offset: 0,
    pendingUpdates: false,
    filter: { endpoint_id: '', state: '', kind: '', q: '' },
  },
  detail: null,
  detailLoading: false,
  detailError: '',
  preview: null,
  previewLoading: false,
  previewAttachmentId: null,
  previewError: '',
  created: null,
  // Jenkins Notification 的独立 Basic 密码；只在生成/轮换后显示一次。
  notification: null,
  // Hook → DeepSeek 分析:准备页与交接记录。发送只发生在工作台,这里只准备。
  analysis: {
    visible: false,
    mode: 'prepare',
    plan: null,
    eventHandoffCount: 0,
    planError: '',
    loading: false,
    sessions: null,
    sessionsLoading: false,
    submitting: false,
    submitError: '',
    waiting: '',
  },
});

// 旧请求的结果不许覆盖新请求：切筛选、连点两行、翻页都会产生在途请求。
let inboxSeq = 0;
let detailSeq = 0;
let previewSeq = 0;
let credentialSeq = 0;
let notificationSeq = 0;
let statusSeq = 0;
let endpointsSeq = 0;
let hookNotificationsSeq = 0;
let latestNotifiedEvent;

export function stateLabel(state) {
  return {
    ready: '已接收',
    receiving: '接收中',
    unavailable: '不可用',
    expired: '已过期',
    evicted: '已清理（超限）',
  }[state] || state || '未知';
}

export function stateTagType(state) {
  return {
    ready: 'success',
    receiving: 'warning',
    unavailable: 'danger',
    expired: 'info',
    evicted: 'info',
  }[state] || 'info';
}

export function kindLabel(kind) {
  return { image: '图片', log: '日志', text: '文本', parameters: '参数' }[kind] || kind || '附件';
}

export function hookTime(ms) {
  const value = Number(ms);
  if (!Number.isFinite(value) || value <= 0) return '—';
  const date = new Date(value);
  const pad = (n) => String(n).padStart(2, '0');
  return date.getFullYear() + '-' + pad(date.getMonth() + 1) + '-' + pad(date.getDate()) + ' ' + pad(date.getHours()) + ':' + pad(date.getMinutes());
}

export function attachmentSummary(row) {
  if (row.state === 'receiving') return '接收中（' + (row.stored_attachments || 0) + '/' + (row.attachment_count || 0) + '）';
  if (!row.attachment_count) return '无附件';
  return row.attachment_count + ' 个附件 · ' + formatBytes(row.attachment_bytes);
}

export function inboxEmptyText(status, filtersActive) {
  if (filtersActive) return '没有符合筛选条件的事件';
  if (!status || status.running) return '暂未收到事件';
  if (status.config?.enabled) return '接收服务已暂停：请在「设置」中重新选择可信网卡并启用';
  return '接收服务未开启：在「设置」中开启后，发送方才能连接';
}

/// 发送方要填的地址由服务实际绑定的内网 IP、端口与接入点 ID 拼出，不含令牌。
/// 未运行或地址不可用时返回空串，不允许复制不可用占位符。
function receiverAddress() {
  const port = hookStore.status?.config?.port;
  const host = hookStore.status?.lan_ip;
  return host && port && hookStore.status?.running ? 'http://' + host + ':' + port : '';
}

export function endpointAddress(endpoint) {
  const base = receiverAddress();
  return base && endpoint ? base + '/hooks/v1/endpoints/' + endpoint.id : '';
}

export function mcpAddress(endpoint) {
  const base = receiverAddress();
  return base && endpoint?.enabled && endpoint.mcp_enabled ? base + '/mcp/hooks/' + endpoint.id : '';
}

/// Jenkins Notification 的入口地址；Basic 密码不走 URL，由调用方另存。
export function notificationUrl(endpoint) {
  const base = endpointAddress(endpoint);
  return base ? base + '/jenkins-notification' : '';
}

export async function copyText(text, label) {
  try {
    await navigator.clipboard.writeText(text);
    toastSuccess(label + '已复制');
    return true;
  } catch (e) {
    toastActionError('复制' + label + '失败', e, '请手动选中文本复制');
    return false;
  }
}

export async function refreshHooksStatus() {
  const seq = ++statusSeq;
  try {
    const status = await invoke('hooks_status');
    if (seq !== statusSeq) return false;
    hookStore.status = status;
    hookStore.statusError = '';
    return true;
  } catch (e) {
    if (seq !== statusSeq) return false;
    hookStore.statusError = '读取 Hook 状态失败：' + e;
    return false;
  }
}

export async function loadEndpoints() {
  const seq = ++endpointsSeq;
  try {
    const rows = (await invoke('hooks_list_endpoints')) || [];
    if (seq !== endpointsSeq) return false;
    hookStore.endpoints = rows;
    hookStore.endpointsError = '';
    return true;
  } catch (e) {
    if (seq !== endpointsSeq) return false;
    hookStore.endpointsError = '读取接入点失败：' + e;
    return false;
  }
}

// 独立于列表筛选和翻页，设置/接入点页签中也能发现新投递。
export async function pollHookNotifications() {
  const seq = hookNotificationsSeq;
  try {
    const result = await invoke('hooks_inbox_list', { filter: { limit: 1, offset: 0 } });
    if (seq !== hookNotificationsSeq) return;
    const latest = result.items?.[0] || null;
    if (latestNotifiedEvent === undefined) latestNotifiedEvent = latest;
    else if (latest && (!latestNotifiedEvent || (latest.id !== latestNotifiedEvent.id && latest.received_at >= latestNotifiedEvent.received_at))) {
      latestNotifiedEvent = latest;
      hookStore.hasNewMessages = true;
      toast('Hook 收到新的投递，请在收件箱查看');
    }
  } catch {
    // 后台检查失败时保留基线，下一轮重试，不打断当前操作。
  }
}

export function cancelHookNotifications() {
  hookNotificationsSeq += 1;
  latestNotifiedEvent = undefined;
}

export async function loadInbox() {
  const seq = ++inboxSeq;
  const filter = hookStore.inbox.filter;
  hookStore.inbox.loading = true;
  hookStore.inbox.pendingUpdates = false;
  hookStore.inbox.error = '';
  try {
    const result = await invoke('hooks_inbox_list', {
      filter: {
        endpoint_id: filter.endpoint_id || null,
        state: filter.state || null,
        attachment_kind: filter.kind || null,
        q: filter.q.trim() || null,
        limit: INBOX_PAGE_SIZE,
        offset: hookStore.inbox.offset,
      },
    });
    if (seq !== inboxSeq) return;
    // 删除或容量清理可能让末页消失；回退后仍沿用请求序号保护。
    const lastOffset = Math.max(0, Math.ceil((result.total || 0) / INBOX_PAGE_SIZE) - 1) * INBOX_PAGE_SIZE;
    if (hookStore.inbox.offset > lastOffset) {
      hookStore.inbox.offset = lastOffset;
      return await loadInbox();
    }
    hookStore.inbox.items = result.items || [];
    hookStore.inbox.total = result.total || 0;
    hookStore.hasNewMessages = false;
  } catch (e) {
    if (seq !== inboxSeq) return;
    hookStore.inbox.error = '读取收件箱失败：' + e;
  } finally {
    if (seq === inboxSeq) hookStore.inbox.loading = false;
  }
}

// 后台检查不换页、不挪动现有行；有新增/清理时由用户点一次应用。
export async function pollInbox() {
  if (hookStore.inbox.loading) return;
  const seq = inboxSeq;
  const snapshot = JSON.stringify([hookStore.inbox.filter, hookStore.inbox.offset]);
  const filter = hookStore.inbox.filter;
  try {
    const result = await invoke('hooks_inbox_list', { filter: {
      endpoint_id: filter.endpoint_id || null, state: filter.state || null,
      attachment_kind: filter.kind || null, q: filter.q.trim() || null,
      limit: INBOX_PAGE_SIZE, offset: hookStore.inbox.offset,
    } });
    if (seq !== inboxSeq || snapshot !== JSON.stringify([hookStore.inbox.filter, hookStore.inbox.offset])) return;
    const items = result.items || [];
    const sameRows = items.map(row => row.id).join(',') === hookStore.inbox.items.map(row => row.id).join(',');
    if (sameRows && result.total === hookStore.inbox.total) {
      hookStore.inbox.items = items;
      hookStore.inbox.pendingUpdates = false;
    } else if (!hookStore.inbox.items.length) {
      hookStore.inbox.items = items;
      hookStore.inbox.total = result.total || 0;
      hookStore.inbox.pendingUpdates = false;
    } else hookStore.inbox.pendingUpdates = true;
  } catch {
    // 后台请求失败不盖掉用户正在查看的内容；手动刷新仍显示明确错误。
  }
}

export function cancelInboxRequests() {
  inboxSeq += 1;
  hookStore.inbox.loading = false;
}

// 命令本身不含秘密：发送机交互式输入已复制的令牌，不进入历史。
export function testCommand(endpoint, shell = 'powershell') {
  const base = endpointAddress(endpoint);
  if (!base) return '';
  if (shell === 'bash') return [
    'read -rsp "Hook token: " HOOK_TOKEN; echo',
    'HOOK_TEST_ID="test-$(date +%s)-$RANDOM"',
    `curl --noproxy '*' --fail -X POST '${base}/events' -H "Authorization: Bearer $HOOK_TOKEN" -H 'Content-Type: application/json' --data-binary @- <<EOF`,
    '{"schema_version":"1.0","external_id":"$HOOK_TEST_ID","event_type":"text","occurred_at":"$(date -u +%Y-%m-%dT%H:%M:%SZ)","title":"LAN test","text":"LAN connection test","commit":true}',
    'EOF',
    'unset HOOK_TOKEN',
  ].join('\n');
  return [
    "$token = Read-Host 'Hook token' -AsSecureString",
    "$body = @{ schema_version = '1.0'; external_id = [guid]::NewGuid().ToString(); event_type = 'text'; occurred_at = [DateTime]::UtcNow.ToString('o'); title = 'LAN test'; text = 'LAN connection test'; commit = $true } | ConvertTo-Json",
    "$ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($token)",
    'try {',
    '  $headers = @{ Authorization = "Bearer " + [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr) }',
    '  $oldProxy = [System.Net.WebRequest]::DefaultWebProxy',
    '  [System.Net.WebRequest]::DefaultWebProxy = $null',
    '  try {',
    `    if ($PSVersionTable.PSVersion.Major -ge 6) { Invoke-RestMethod -Uri '${base}/events' -Method Post -Headers $headers -ContentType 'application/json' -Body $body -NoProxy -MaximumRedirection 0 }`,
    `    else { Invoke-RestMethod -Uri '${base}/events' -Method Post -Headers $headers -ContentType 'application/json' -Body $body -MaximumRedirection 0 }`,
    '  } finally { [System.Net.WebRequest]::DefaultWebProxy = $oldProxy }',
    '} finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr); Remove-Variable token,headers,oldProxy -ErrorAction SilentlyContinue }',
  ].join('\n');
}

export function refreshInbox() {
  return Promise.all([loadInbox(), refreshHooksStatus(), loadEndpoints()]);
}

export function setInboxFilter(patch = {}) {
  Object.assign(hookStore.inbox.filter, patch);
  hookStore.inbox.offset = 0;
  return loadInbox();
}

export function turnInboxPage(delta) {
  const total = hookStore.inbox.total;
  const offset = hookStore.inbox.offset + delta * INBOX_PAGE_SIZE;
  if (offset < 0 || offset >= total) return Promise.resolve();
  hookStore.inbox.offset = offset;
  return loadInbox();
}

export async function openEvent(id) {
  const seq = ++detailSeq;
  previewSeq += 1;
  hookStore.detail = null;
  hookStore.analysis.eventHandoffCount = 0;
  hookStore.detailError = '';
  hookStore.preview = null;
  hookStore.previewError = '';
  hookStore.previewLoading = false;
  hookStore.previewAttachmentId = null;
  hookStore.detailLoading = true;
  try {
    const detail = await invoke('hooks_event_detail', { eventId: id });
    if (seq !== detailSeq) return;
    hookStore.detail = detail;
    void refreshAnalysisPlan();
  } catch (e) {
    if (seq !== detailSeq) return;
    hookStore.detailError = '读取事件失败：' + e;
  } finally {
    if (seq === detailSeq) hookStore.detailLoading = false;
  }
}

/// 关窗即作废在途响应：否则迟到的详情会落到下一件打开的事件上。
export function closeDetail() {
  detailSeq += 1;
  previewSeq += 1;
  hookStore.detail = null;
  hookStore.detailError = '';
  hookStore.detailLoading = false;
  hookStore.preview = null;
  hookStore.previewError = '';
  hookStore.previewLoading = false;
  hookStore.previewAttachmentId = null;
  closeAnalysis();
  hookStore.analysis.plan = null;
  hookStore.analysis.planError = '';
  hookStore.analysis.eventHandoffCount = 0;
}

export async function loadAttachmentPreview(attachment, offset = 0) {
  const eventId = hookStore.detail?.event?.id;
  if (!eventId) return;
  const seq = ++previewSeq;
  hookStore.previewLoading = true;
  hookStore.previewAttachmentId = attachment.id;
  hookStore.previewError = '';
  try {
    const preview = await invoke('hooks_attachment_preview', {
      eventId,
      attachmentId: attachment.id,
      offset,
    });
    if (seq !== previewSeq) return;
    hookStore.preview = { ...preview, attachment_id: attachment.id, filename: attachment.filename, encoding: attachment.encoding };
  } catch (e) {
    if (seq !== previewSeq) return;
    hookStore.previewError = '读取附件失败：' + e;
  } finally {
    if (seq === previewSeq) {
      hookStore.previewLoading = false;
      hookStore.previewAttachmentId = null;
    }
  }
}

export function deleteEvent(id) {
  return withLoading('hooksDeleteEvent', async () => {
    try {
      await invoke('hooks_delete_event', { eventId: id });
    } catch (e) {
      toastActionError('删除事件失败', e, '刷新收件箱后重试');
      throw e;
    }
    toastSuccess('事件与附件文件已永久删除');
    await Promise.all([loadInbox(), refreshHooksStatus(), loadEndpoints()]);
  });
}

export function createEndpoint(name, kinds) {
  return withLoading('hooksCreateEndpoint', async () => {
    const seq = ++credentialSeq;
    try {
      const created = await invoke('hooks_create_endpoint', { name, allowedKinds: kinds });
      endpointsSeq += 1;
      if (seq === credentialSeq) hookStore.created = created;
      await Promise.all([loadEndpoints(), refreshHooksStatus()]);
      return created;
    } catch (e) {
      toastActionError('创建接入点失败', e, '名称最多 64 个字符；至少允许一种内容类型');
      throw e;
    }
  });
}

export function setEndpointEnabled(id, enabled) {
  return updateEndpointAccess(id, () => invoke('hooks_set_endpoint_enabled', { id, enabled }), '更新接入点状态失败');
}

export function setEndpointMcpEnabled(id, enabled) {
  return updateEndpointAccess(id, () => invoke('hooks_set_endpoint_mcp_enabled', { id, enabled }), '更新 MCP 权限失败');
}

function updateEndpointAccess(id, update, message) {
  return withLoading('hooksEndpoint:' + id, async () => {
    try {
      const row = await update();
      endpointsSeq += 1;
      hookStore.endpoints = hookStore.endpoints.map((item) => (item.id === row.id ? row : item));
    } catch (e) {
      toastActionError(message, e, '刷新接入点列表后重试');
      throw e;
    }
  });
}

export function rotateEndpointToken(id) {
  return withLoading('hooksRotate:' + id, async () => {
    const seq = ++credentialSeq;
    try {
      const created = await invoke('hooks_rotate_endpoint_token', { id });
      if (seq === credentialSeq) hookStore.created = created;
      return created;
    } catch (e) {
      toastActionError('更换密钥失败', e, '请刷新接入点列表后重试');
      throw e;
    }
  });
}

export function rotateNotificationToken(id) {
  return withLoading('hooksNotification:' + id, async () => {
    const seq = ++notificationSeq;
    try {
      const created = await invoke('hooks_rotate_endpoint_notification_token', { id });
      endpointsSeq += 1;
      if (seq === notificationSeq) hookStore.notification = created;
      hookStore.endpoints = hookStore.endpoints.map((item) =>
        item.id === created.endpoint.id ? created.endpoint : item
      );
      return created;
    } catch (e) {
      toastActionError('生成通知凭据失败', e, '刷新接入点列表后重试');
      throw e;
    }
  });
}

export function clearNotificationCredential() {
  notificationSeq += 1;
  hookStore.notification = null;
}

export function deleteEndpoint(id) {
  return withLoading('hooksDeleteEndpoint:' + id, async () => {
    try {
      await invoke('hooks_delete_endpoint', { id });
      endpointsSeq += 1;
    } catch (e) {
      toastActionError('删除接入点失败', e, '刷新接入点列表后重试');
      throw e;
    }
    toastSuccess('接入点已删除，旧密钥已立即失效；已收到的事件仍保留在收件箱');
    await Promise.all([loadEndpoints(), refreshHooksStatus()]);
  });
}

// 关闭或卸载后作废在途凭据；后台操作仍完成，但秘密不回填到新页面。
export function clearCreatedEndpoint() {
  credentialSeq += 1;
  hookStore.created = null;
}

export function saveHooksConfig(enabled, port, network = {}) {
  return withLoading('hooksSaveConfig', async () => {

    try {
      statusSeq += 1;
      hookStore.status = await invoke('hooks_save_config', { enabled, port, ...network });
      statusSeq += 1;
      hookStore.statusError = '';
      if (hookStore.status?.running) toastSuccess('Hook 接收服务运行中');
      else if (enabled) toastActionError('Hook 接收服务已暂停', hookStore.status?.last_error || '当前没有可用的可信监听地址', '重新选择在线的可信网卡并保存');
      else toastSuccess('Hook 接收服务已停止');
      return true;
    } catch (e) {
      const hint = network.disableOnly ? '检查配置目录并重试停用' : '确认可信网卡仍在线，并检查端口和允许的内网网段';
      toastActionError('保存 Hook 设置失败', e, hint);
      await refreshHooksStatus();
      return false;
    }
  });
}

// ---------------------------------------------------------------------------
// Hook → DeepSeek 分析(设计契约见 docs/features/hooks/deepseek-analysis-design.md)
// ---------------------------------------------------------------------------

let analysisSeq = 0;
let analysisPlanSeq = 0;
let analysisSessionsSeq = 0;
let analysisAttempt;

async function fetchPlan({ background = false } = {}) {
  const analysis = hookStore.analysis;
  const eventId = hookStore.detail?.event?.id ?? null;
  const allRecords = !background && analysis.mode === 'manage';
  if (!allRecords && !eventId) return;
  const seq = ++analysisPlanSeq;
  if (!background) {
    analysis.loading = true;
    analysis.planError = '';
  }
  try {
    const plan = await invoke('hooks_analysis_plan', { eventId: allRecords ? null : eventId });
    if (seq !== analysisPlanSeq) return;
    if (!allRecords) analysis.eventHandoffCount = plan.handoffs?.length || 0;
    if (!background || !analysis.visible) analysis.plan = plan;
  } catch (e) {
    if (seq !== analysisPlanSeq || background) return;
    analysis.plan = null;
    analysis.planError = '读取分析配置失败：' + e;
  } finally {
    if (seq === analysisPlanSeq && !background) analysis.loading = false;
  }
}

export async function openAnalysis(mode = 'prepare') {
  analysisSeq += 1;
  analysisSessionsSeq += 1;
  const analysis = hookStore.analysis;
  analysis.visible = true;
  analysis.mode = mode;
  analysis.sessions = null;
  analysis.sessionsLoading = false;
  analysis.submitting = false;
  analysis.submitError = '';
  analysis.waiting = '';
  await fetchPlan();
}

export function refreshAnalysisPlan() {
  if (hookStore.analysis.visible) return Promise.resolve();
  return fetchPlan({ background: true });
}

export function closeAnalysis() {
  analysisSeq += 1;
  analysisPlanSeq += 1;
  analysisSessionsSeq += 1;
  const analysis = hookStore.analysis;
  analysis.visible = false;
  analysis.loading = false;
  analysis.sessionsLoading = false;
  analysis.sessions = null;
  analysis.submitting = false;
  analysis.submitError = '';
  analysis.waiting = '';
}

export async function loadAnalysisSessions() {
  const seq = ++analysisSessionsSeq;
  const analysis = hookStore.analysis;
  analysis.sessionsLoading = true;
  try {
    const view = await invoke('hooks_analysis_sessions');
    if (seq !== analysisSessionsSeq) return;
    analysis.sessions = view;
  } catch (e) {
    if (seq !== analysisSessionsSeq) return;
    analysis.sessions = { available: false, reason: String(e), items: [] };
  } finally {
    if (seq === analysisSessionsSeq) analysis.sessionsLoading = false;
  }
}

async function waitForAnalysis(handoffId, seq, opening = false) {
  const analysis = hookStore.analysis;
  // 155s = 后端 PENDING_TTL 150s + 5s 余量：先让后端把超时落账，UI 只做兜底提示。
  const deadline = Date.now() + 155_000;
  let lastReadError;
  let pendingReceipt;
  while (seq === analysisSeq && analysis.visible) {
    let status;
    try {
      status = await invoke('hooks_analysis_status', { handoffId });
      lastReadError = undefined;
    } catch (e) {
      lastReadError = e;
    }
    if (seq !== analysisSeq || !analysis.visible) return false;
    if (status?.state === 'attached') {
      analysis.waiting = '';
      return true;
    }
    if (status?.state === 'unconfirmed') {
      analysis.waiting = '';
      analysis.submitError = '已打开原有会话，请检查输入框草稿；如需重新填入内容，可在「管理分析材料」中选择恢复材料。';
      return opening;
    }
    if (status?.state === 'failed' || status?.state === 'unavailable') {
      analysis.waiting = '';
      analysis.submitError = (status.failure || '未能发送到工作台') + '；所选内容已保留，可重试';
      return false;
    }
    if (status?.state === 'receipt-pending') pendingReceipt = status.failure;
    if (Date.now() >= deadline) break;
    analysis.waiting = status?.failure || '正在等待工作台响应，启动可能需要一点时间…';
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
  if (seq === analysisSeq && analysis.visible) {
    analysis.waiting = '';
    analysis.submitError = pendingReceipt || (lastReadError
      ? '工作台暂未响应，读取状态失败：' + lastReadError
      : '工作台响应超时；材料包与记录已保留，可在「管理分析材料」中重试');
  }
  return false;
}

/// 同一份材料与目标重试时使用原请求 ID，确认后才开始新的交接。
export async function submitAnalysisHandoff({ includeBody, logs, workspace }) {
  const eventId = hookStore.detail?.event?.id;
  const analysis = hookStore.analysis;
  if (!eventId || analysis.submitting) return false;
  const seq = analysisSeq;
  const selection = { eventId, includeBody, logs, workspace };
  const key = JSON.stringify(selection);
  if (analysisAttempt?.key !== key) {
    analysisAttempt = { key, requestId: 'ha-req-' + (globalThis.crypto?.randomUUID?.() || Date.now() + '-' + Math.floor(Math.random() * 1e9)) };
  }
  const attempt = analysisAttempt;
  analysis.submitting = true;
  analysis.submitError = '';
  analysis.waiting = '';
  try {
    const ack = await invoke('hooks_analysis_handoff', { request: { ...selection, requestId: attempt.requestId } });
    if (seq !== analysisSeq) return false;
    const ok = await waitForAnalysis(ack.handoffId, seq);
    if (ok && analysisAttempt === attempt) analysisAttempt = undefined;
    return ok;
  } catch (e) {
    if (seq !== analysisSeq) return false;
    analysis.submitError = '准备分析材料失败：' + e + '；当前选择已保留，可调整后重试';
    return false;
  } finally {
    if (seq === analysisSeq) analysis.submitting = false;
  }
}

/// 从记录恢复同一目标。已交付材料的再次追加需要明确选择。
export async function reopenAnalysisRecord(handoffId, restoreMaterials = false) {
  const analysis = hookStore.analysis;
  if (analysis.submitting) return false;
  const seq = analysisSeq;
  analysis.submitting = true;
  analysis.submitError = '';
  analysis.waiting = '';
  try {
    await invoke('hooks_analysis_reopen', { handoffId, restoreMaterials });
    if (seq !== analysisSeq) return false;
    const ok = await waitForAnalysis(handoffId, seq, true);
    if (seq === analysisSeq) await fetchPlan();
    if (ok) toastSuccess('已定位原工作台会话');
    return ok;
  } catch (e) {
    if (seq === analysisSeq) analysis.submitError = '无法恢复这次分析：' + e;
    return false;
  } finally {
    if (seq === analysisSeq) analysis.submitting = false;
  }
}

/// 删除材料包与壳侧记录;内核会话与工作台历史不动。
export function deleteAnalysisRecord(handoffId) {
  return withLoading('hooksAnalysisDelete:' + handoffId, async () => {
    try {
      await invoke('hooks_analysis_delete', { handoffId });
    } catch (e) {
      toastActionError('删除分析材料失败', e, '请检查数据目录权限后重试');
      throw e;
    }
    toastSuccess('材料包与记录已删除；工作台中的会话不受影响');
    if (hookStore.analysis.visible) await fetchPlan();
    else await refreshAnalysisPlan();
  });
}
