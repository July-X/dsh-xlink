// OpenAI API Key 的组织、Key 与用量管理已迁到 DSH 工作台「设置 → OpenAI API Key」。
// 壳只负责启停内置插件并启动/唤起工作台，不再转发管理数据。
import { withLoading } from '../shell/loading.js';
import { startWorkbench, store } from '../store.js';
import { loadBuiltinStatus, setBuiltinEnabled } from './builtin.js';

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
