// 「还没配置模型」引导的状态。
//
// 判据在工作台那边：模型目录里有没有模型，只有内核知道。工作台页面把结论报给
// 壳（model_setup_state），壳落盘并广播；概览页据此决定要不要显示那条指引。
//
// 结论为 null = 工作台从没报过（这台机器上还没跑起来过），此时也按「还没配」
// 处理：模型是在工作台的设置里配的，跑都没跑过就不可能配过。
//
// `failed` 记的是「这次没读到」：读失败时 `configured` 保持原样（首次读就是
// null，判据仍按「还没配」处理），但界面要能分清「没读到」和「确认没有模型」。
import { reactive } from 'vue';
import { invoke, listen } from './shell/bridge.js';

export const modelSetup = reactive({ configured: null, failed: false });
let revision = 0;

// 引导只在「工作台确认过没有模型」时出现。null = 工作台从没报过（这台机器上还没跑
// 起来过），那时也按「还没配」处理：模型是在工作台的设置里配的，跑都没跑过就
// 不可能配过。
export function shouldShowModelSetup(configured) {
  return configured !== true;
}

export async function refreshModelSetup() {
  const request = ++revision;
  try {
    const status = await invoke('model_setup_status');
    if (request === revision) {
      modelSetup.configured = typeof status?.configured === 'boolean' ? status.configured : null;
      modelSetup.failed = false;
    }
  } catch {
    // 读取失败时保留上一次已知状态，但**要标出这次没读到**：
    // configured 仍是 null 时，判据按「还没配」处理（见 shouldShowModelSetup），
    // 不标的话界面会把「没读到」说成「确认没有模型」。
    if (request === revision) modelSetup.failed = true;
  }
}

// 跟着工作台的实时上报走：用户在设置里配好模型后，工作台会把新结论推过来。
export function followModelSetup() {
  let disposed = false;
  let unlisten;
  listen('model-setup-state', (event) => {
    const configured = event?.payload?.configured;
    if (!disposed && typeof configured === 'boolean') {
      revision += 1;
      modelSetup.configured = configured;
      modelSetup.failed = false;
    }
  })
    .then((off) => { if (disposed) off?.(); else unlisten = off; })
    .catch(() => {})
    .then(() => { if (!disposed) void refreshModelSetup(); });
  return () => { disposed = true; revision += 1; unlisten?.(); };
}

// 「去设置」：打开工作台并把设置面板开到「模型」页。「模型」页只存在于内核
// 工作台，壳这一侧只能把意图递过去。
export async function openModelSettings() {
  return invoke('open_model_settings');
}
