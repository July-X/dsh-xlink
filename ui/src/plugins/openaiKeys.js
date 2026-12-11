// OpenAI API Key 管理：管理面板与内置插件 Host 之间的唯一动作面。
//
// 壳 Rust 的 `openai_keys_rpc` 只转发白名单方法；这里不缓存 Key、不拼凭据，
// 只把插件返回的脱敏状态交给对话框。
import { ref } from 'vue';
import { invoke } from '../shell/bridge.js';
import { withLoading } from '../shell/loading.js';
import { startWorkbench, store } from '../store.js';
import { loadBuiltinStatus, setBuiltinEnabled } from './builtin.js';

// 工作台点「打开 dsh-xlink 管理面板」后，主壳用这个一次性请求把插件页
// 切到 OpenAI Key 管理。用模块级 ref 而不是窗口事件：插件面板可能尚未挂载，
// 直接广播事件会丢掉；ref 在面板挂载时由 immediate watch 接住。
export const openaiKeysRequested = ref(false);

export function prepareOpenaiKeys(plugin) {
  return withLoading('openaiKeysSetup', async () => {
    if (plugin.requestedEnabled && store.view?.kernel?.running) return true;
    return startWorkbench({
      openWindow: false,
      enablePlugin: plugin.requestedEnabled ? undefined : async () => {
        try {
          await setBuiltinEnabled(plugin.id, true);
        } catch (error) {
          await loadBuiltinStatus();
          throw error;
        }
      },
    });
  });
}

function rpc(method, payload) {
  return invoke('openai_keys_rpc', { method, payload: payload || {} });
}

export function loadOpenaiKeys() {
  // 带上账单快照：管理弹窗打开时先显示上次成功的数据，不自动发起查询。
  return rpc('state', { billingSnapshots: true });
}

export function addOpenaiAccount(label) {
  return rpc('addAccount', { label });
}

export function renameOpenaiAccount(accountId, label) {
  return rpc('renameAccount', { accountId, label });
}

export function removeOpenaiAccount(accountId) {
  return rpc('removeAccount', { accountId });
}

export function addOpenaiKey(accountId, label, key) {
  return rpc('addKey', { accountId, label, key });
}

export function activateOpenaiKey(keyId) {
  return rpc('activateKey', { keyId });
}

export function restoreOriginalOpenaiKey() {
  return rpc('restoreOriginal');
}

export function removeOpenaiKey(keyId) {
  return rpc('removeKey', { keyId });
}

export function setOpenaiAdminKey(accountId, key) {
  return rpc('setAdminKey', { accountId, key });
}

export function clearOpenaiAdminKey(accountId) {
  return rpc('clearAdminKey', { accountId });
}

export function loadOpenaiBilling(accountId, refresh = false) {
  return rpc('billing', { accountId, refresh });
}

export function formatOpenaiKeyMask(masked) {
  return masked.replace(/•{2,}/g, '…');
}

export function formatOpenaiMoney(value, currency) {
  const number = Number(value ?? 0);
  const code = String(currency ?? 'usd').toLowerCase();
  return code === 'usd'
    ? '$' + number.toFixed(2)
    : number.toFixed(2) + ' ' + code.toUpperCase();
}

export function formatOpenaiCount(value) {
  return new Intl.NumberFormat('zh-CN').format(Number(value ?? 0));
}

export function formatOpenaiTime(value) {
  if (typeof value !== 'string' || value.length === 0) return '—';
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? '—' : date.toLocaleString('zh-CN');
}

export function formatOpenaiUnix(value) {
  const number = Number(value);
  if (!Number.isFinite(number) || number <= 0) return '—';
  return new Date(number * 1000).toLocaleString('zh-CN');
}
