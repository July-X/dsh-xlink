// `appendPluginRecord` 在内核 0.2.3-alpha.4 从 `dsh-session` 迁到
// `dsh-session-store`。两种布局都可能出现，所以按能力解析而不是按版本号判断。
//
// 两个包都不能静态 import：`dsh-session-store` 在 alpha.3 不存在，静态 import
// 会让整个插件加载失败（peers 里它是 optional，物化不会为旧内核建这条链接）。
// 先试新布局、失败或未导出时回退旧布局；都不可用时在加载期报错，此时内核
// 预检 `kernel_compat::probe` 已经拦下了接线。
const providers = ["@deepseek-ai/dsh-session-store", "@deepseek-ai/dsh-session"];

export async function loadAppendPluginRecord(
  load = (specifier) => import(specifier),
) {
  const attempts = [];
  for (const specifier of providers) {
    try {
      const module = await load(specifier);
      if (typeof module.appendPluginRecord === "function") return module.appendPluginRecord;
      attempts.push(`${specifier} 未导出 appendPluginRecord`);
    } catch (error) {
      attempts.push(`${specifier}: ${error?.message ?? String(error)}`);
    }
  }
  throw new Error(
    `内核未提供 appendPluginRecord（dsh-session-store 与 dsh-session 都不可用）：${attempts.join("；")}`,
  );
}
