// 主面板和工作台共用 Rust 账号服务；这里不读取、保存或返回令牌。
import { reactive, watch } from 'vue';
import { invoke, listen } from '../shell/bridge.js';
import { isLoading, withLoading } from '../shell/loading.js';

export const accountStore = reactive({ status: null, error: '', readError: '' });
let revision = 0;
const ACTIONS = new Set(['openai_authorize_start', 'openai_authorize_cancel', 'openai_logout', 'openai_catalog_refresh']);

export function accountText() {
  const status = accountStore.status;
  if (!status) return accountStore.readError ? '账号状态不可用' : '正在读取账号状态…';
  if (status.phase === 'authorizing') return '登录进行中，请在系统浏览器完成授权';
  if (status.phase === 'reauth-required') return '需要重新登录';
  if (status.phase === 'authorized') return `已登录${status.email ? ' · ' + status.email : ''}`;
  return '未登录';
}

export async function refreshAccount() {
  return withLoading('openaiAccountRefresh', async () => {
    const ticket = ++revision;
    try {
      const status = await invoke('openai_account_status');
      if (ticket !== revision) return;
      accountStore.status = status;
      accountStore.readError = '';
    } catch (error) {
      if (ticket === revision) accountStore.readError = `读取账号状态失败：${error}；请重试或查看日志`;
    }
  });
}

export async function runAccountAction(command, confirmLogout) {
  if (!ACTIONS.has(command) || isLoading('openaiAccountAction')) return;
  return withLoading('openaiAccountAction', async () => {
    const ticket = ++revision;
    accountStore.error = '';
    try {
      let invokeArgs;
      if (command === 'openai_logout') {
        const current = await invoke('openai_account_status');
        if (ticket !== revision) return;
        accountStore.status = current;
        const count = current.accountCount;
        if (!Number.isInteger(count) || count < 1 || current.phase === 'authorizing') {
          throw new Error('无法确认待退出的账号数量，请刷新状态');
        }
        const confirmed = await confirmLogout('全部退出',
          `确定清除全部 ${count} 个 ChatGPT 账号的本地凭据，并尝试吊销各账号的远端授权？`, '全部退出');
        if (!confirmed || ticket !== revision) return;
        const latest = await invoke('openai_account_status');
        if (ticket !== revision) return;
        if (latest.accountCount !== count || latest.phase === 'authorizing') {
          accountStore.status = latest;
          throw new Error('账号状态已变化，请重新确认');
        }
        invokeArgs = { expectedAccountCount: count };
      }
      const status = await invoke(command, invokeArgs);
      if (ticket === revision) accountStore.status = status;
    } catch (error) {
      if (ticket === revision) accountStore.error = `账号操作失败：${error}；请重试或查看日志`;
    }
  });
}

// 轮询间隔按账号相位定，而不是固定 5s。
//
// 只有授权进行中才需要盯：完成态有 `openai-account-changed` 事件兜底，稳态下
// 每读一次账号状态都要起一次系统凭据库子进程（macOS `security` / Windows
// PowerShell，见 `openai/vault.rs`）。固定 5s 意味着面板常开一天就是
// 86400/5 = 17280 次进程创建——Windows 上每次 PowerShell 冷启动几百毫秒 CPU。
const AUTHORIZING_POLL_MS = 5000;
const IDLE_POLL_MS = 60_000;

// 事件只用于唤醒读取，状态仍以 Rust 查询为准。轮询兜底覆盖工作台发起登录
// 的 authorizing 阶段（后端目前只在流程完成时广播）及错过的事件。
export function followAccount() {
  let disposed = false;
  let unlisten;
  let timer;
  let stopWatch;
  // 代次：相位变化会重排定时器，而正在 `await refresh()` 的那个回调仍会在
  // 结束后再排一次。没有代次就会留下两个定时器，轮询频率翻倍——正是这一段
  // 要省下来的开销。
  let generation = 0;
  const refresh = () => { if (!disposed && !isLoading('openaiAccountAction')) return refreshAccount(); };
  // 自调度而非固定 setInterval：refreshAccount 会更新 accountStore.status，
  // 所以下一轮间隔能按**刷新后的**相位决定。
  const schedule = () => {
    if (disposed) return;
    const authorizing = accountStore.status?.phase === 'authorizing';
    const mine = ++generation;
    timer = setTimeout(async () => {
      if (disposed || mine !== generation) return;
      await refresh();
      schedule();
    }, authorizing ? AUTHORIZING_POLL_MS : IDLE_POLL_MS);
  };
  // 相位变化时**立即重排**。只靠定时器触发时再读相位是不够的：用户点下登录
  // 之后，当前那一次 60s 定时器不会提前到期，于是授权进度最多 60s 才刷新
  // 一次——比改动前的固定 5s 还慢，降频就降过头了。
  stopWatch = watch(() => accountStore.status?.phase, () => {
    if (disposed) return;
    clearTimeout(timer);
    schedule();
  });
  listen('openai-account-changed', refresh).then((off) => {
    if (disposed) off?.();
    else unlisten = off;
  }).catch((error) => {
    if (!disposed) accountStore.error = `账号状态实时同步异常（${error}），已切换为定时刷新`;
  });
  refresh();
  schedule();
  return () => {
    if (disposed) return;
    disposed = true;
    ++generation;          // 作废任何正在 await 的回调，它醒来后不会再排下一轮
    clearTimeout(timer);
    stopWatch?.();
    unlisten?.();
    ++revision;
  };
}
