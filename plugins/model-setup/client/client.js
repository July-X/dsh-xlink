/**
 * 首次配置模型的引导：工作台这一侧只做两件事。
 *
 * 1. 把「当前实例有没有可用模型」报给壳——壳的概览页据此决定要不要显示那条
 *    指引。判据是内核的模型目录（哪些 provider 真的可用），不是「有没有登录」：
 *    登录了却没配模型的用户照样发不出消息。
 * 2. 听壳的「打开设置」事件，把设置面板开到「模型」页——「模型」页只存在于
 *    内核工作台，壳自己的界面没有这一页，两边要靠这条通道接上。
 *
 * 两个方向都不碰会话正文，也不读写凭据：目录只用来数「有几个模型」。
 */
window.__ModuleLoader__.load({
  id: 'xlink-model-setup',
  factory: () => ({
    // `remote` 是懒代理：不显式 inject 它下面的命名空间，取 `remote.models`
    // 会直接抛「cannot get property "remote.models" without inject」。
    inject: ['slots', 'remote', 'remote.models'],
    apply(ctx) {
      const invoke = window.__TAURI_INTERNALS__?.invoke;

      // 与内核「模型」页同一批失效事件：设置改了、凭据换了、模型适配器变了，
      // 结论都得重算。
      const CATALOG_EVENTS = [
        'llm/models-updated',
        'llm/adapters-updated',
        'settings/document-updated',
        'credentials/record-updated',
        'credentials/reference-updated',
      ];

      function modelCount(catalog) {
        return (catalog?.groups ?? []).reduce((sum, group) => sum + (group.models?.length ?? 0), 0);
      }

      // 有没有可用模型。null = 读不出来（不是「没有模型」），读不出来就不上报。
      async function readConfigured() {
        const response = await ctx.remote.models.catalog();
        // 远端给的是信封（ok / value）；旧形状直接给目录本身。
        const catalog = response?.ok === true ? response.value : response;
        if (!Array.isArray(catalog?.groups)) return null;
        return modelCount(catalog) > 0;
      }

      // 把设置面板开到「模型」页。设置壳的 store 由内核的设置插件注册，
      // 这里只调它自己的动作，不自己拼界面。
      function openModelSettings() {
        const entry = ctx.slots?.entriesOfSlot?.('sidebar.settings')?.[0];
        const store = entry?.options?.store;
        const instance = typeof store?.create === 'function' ? store.create() : store;
        if (typeof instance?.actions?.openSection !== 'function') return false;
        instance.actions.openSection('models');
        return true;
      }

      // 把结论报给壳。壳回一个待办：它点了「去设置」而这页还没接住时，这里接着落。
      async function report() {
        // 没有壳就没有上报对象（内核直起的 web 端）：这一半整段不做事。
        if (typeof invoke !== 'function') return;
        let configured = null;
        try {
          configured = await readConfigured();
        } catch (error) {
          console.warn('model setup: 读模型目录失败', error);
        }
        if (configured === null) return;
        const pending = await invoke('model_setup_state', { configured });
        if (pending === true) openModelSettings();
      }

      // 壳点了「去设置」：这一页直接开到模型页。待办那条路（report）管的是页面
      // 还没接住的情形——那时事件丢了，得由页面自己来取。
      const onRequest = () => {
        openModelSettings();
        void report();
      };
      window.addEventListener('dsh-xlink-open-model-settings', onRequest);
      const disposers = CATALOG_EVENTS.map((event) =>
        ctx.remote?.$on?.(event, () => { void report(); }));
      ctx.on('dispose', () => {
        window.removeEventListener('dsh-xlink-open-model-settings', onRequest);
        for (const dispose of disposers) dispose?.();
      });

      void report();
    },
  }),
});
