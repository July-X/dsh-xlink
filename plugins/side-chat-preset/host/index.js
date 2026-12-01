// 已持久化的侧聊及转正会话在停用侧聊入口后仍需解析这个预设。
export const name = 'xlink-side-chat-preset';
export const inject = ['agentPresets'];
const PRESET_ID = 'xlink-side-chat';

export function apply(ctx) {
  ctx.effect(() => ctx.agentPresets.register({
    id: PRESET_ID,
    name: '侧聊专用',
    description: '侧聊及其转正会话使用的无工具预设',
    order: 999,
    plugins: [],
  }), `${name}: preset`);

  ctx.on('agent/created', ({ agent }) => {
    try {
      const isSideChat = agent?.session?.header?.agentPreset === PRESET_ID
        || ctx.agentPresets.composedPreset?.(agent?.ctx) === PRESET_ID
        || ctx.agentPresets.presetForSession?.(agent?.session) === PRESET_ID;
      if (isSideChat) {
        agent.ctx.tools?.restrict?.({ allow: [] });
        agent.ctx.systemPrompt?.section({
          name: PRESET_ID,
          order: 10300,
          text: 'Answer directly in natural language using the conversation and any quoted material. You have no tools or access to local files. If more information is needed, ask the user to provide it. Do not output tool-call markup or pretend to run commands.',
        });
        if (agent.session?.header?.origin === 'side') agent.ctx.systemPrompt?.suppressRuntimeContext();
      }
    } catch (error) {
      ctx.logger?.warn?.(`${name}: 配置无工具侧聊失败：${String(error?.message ?? error)}`);
    }
  });
}
