// 内置推荐插件：随应用列出的第三方 npm 插件，本身不随包分发。点「安装」才走
// 现有安装流程从 npm 取最新版（spec 不带版本号 = registry 的 dist-tags.latest）。
export const RECOMMENDED_PLUGINS = [
  {
    name: '@xbzbing/dsh-git-panel',
    summary: 'Web GUI 的 IDE 风格 Git 面板：分支与历史、未提交改动的提交 / amend、diff 统计与输入栏分支标记',
  },
  {
    name: 'dsh-synapse',
    summary: '把同一工作区的会话、追问与分支铺成可拖拽缩放的对话地图，可从历史回答开出分支并回到原生对话',
  },
];

/** 中央库里还没有的推荐插件（按包名对行；只有 npm 来源才算已安装，同名 git fork 不能顶掉推荐）。 */
export function pendingRecommended(rows) {
  const installed = new Set(
    (rows || []).filter((row) => row.origin === 'npm').map((row) => row.name),
  );
  return RECOMMENDED_PLUGINS.filter((plugin) => !installed.has(plugin.name));
}

/** 已安装的插件是不是内置推荐：仅 npm 来源算，同名 git fork 仍是三方。 */
export function isRecommended(name, origin) {
  return origin === 'npm' && RECOMMENDED_PLUGINS.some((plugin) => plugin.name === name);
}
