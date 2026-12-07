# dsh-xlink 宣传站

静态站点，直接打开 `index.html`，或在仓库根目录运行：

```sh
python3 -m http.server 8080 --directory website
```

然后访问 <http://localhost:8080>。`features.html` 是功能说明页；站点不依赖构建工具或外部资源。

2026-12-07 更新（v0.8.3-rc.2）：

- 首页新增「最新版本」板块：列出 Windows 安装包、Intel macOS 磁盘映像、macOS 自动更新包与更新器清单，链接指向 `desktop-v0.8.3-rc.2` 的真实 Release 资产；下方是安装前的常见问题。
- 功能页新增 08「显示细节」：字体显示优化与灰度抗锯齿两枚实验开关的边界，配 Windows 主干预收的 ClearType / 灰度对比图。
- 界面图按当前主干（`380be44b`，界面版本 0.8.3-rc.2）重出七张，另补 1040 / 1560 两档响应式变体与分享用的 `og-cover.webp`。
- 两页补上 Open Graph 大图、Twitter 大图与 SoftwareApplication 结构化数据；站点新增 `robots.txt` 与 `sitemap.xml`，指向 canonical 站点。
- 首屏后加「发布事实条」：当前版本、发布日期、发布平台，以及 GitHub Releases 与本版更新日志入口。数字都取自真实 Release，不放外部 badge，也不写 star 数这类没有来源的指标。
- 首屏后加「三步开始」：下载对应平台的安装包、在「内核版本」页装 DSH 内核并启动工作台、在「会话」页配好 `DEEPSEEK_API_KEY` 接着聊。入口分别指向 Releases、README 快速上手和功能页的会话引用，没有编造的 quickstart。
- 下载区补上版本、发布日期、安装包体积、系统要求和 Windows 安装包的 SHA256，写明未做系统代码签名、系统会提示什么、怎么核对。下载按钮旁边加了「3 分钟上手」入口。
- slogan「让对话接着往前走」补了一段说明，放在三步之后，首页与本文件各留一份。

七张界面图基于真实 Vue 管理面板渲染：概览、插件和记忆各含明暗两种主题，另有 MiniMax 深色概览。窗口为 1040×748 CSS 像素、2× 缩放；使用公开虚构的桌面桥响应和示例数据，不读取用户数据。截图由 Windows Edge 模拟 macOS 外观生成，不是 macOS 原生截图或后端功能验收。两种主题使用同一组示例数据。复现步骤见 [截图脚本说明](../scripts/website-preview/README.md)，前后对比见 [网站改动记录](../docs/website-preview/README.md)。功能描述以当前源码与对应专题验收状态为准，未发布的 main 改动可能与下载包不同。

## 下载链接与版本
## slogan 正文

首屏标题是「让对话接着往前走」，三步之后有一段说明：

> 对话不该在换模型、换窗口、换官网的时候断在半路。dsh-xlink 把散在各处的上下文带回同一个桌面工作台：模型可以换，页面可以切，上一段讨论还在原地，接着说就行。

`site.test.mjs` 会比对这段正文与首页是否一致，改文案时两处一起改。


下载入口按当前版本 `v0.8.3-rc.2` 写死到 `desktop-v0.8.3-rc.2` 的 Release 资产，更新器清单用 `releases/latest/download/latest.json`，始终指向最新版本。发布新版本时改 `index.html` 里的版本号即可：`node --test website/site.test.mjs` 会拿 `package.json` 的版本对照站点，版本不同步时直接失败，不会带着过期链接上线。

下载区还写了版本、发布日期、安装包体积和 Windows 安装包的 SHA256。这些数字来自 `desktop-v0.8.3-rc.2` 的 Release 资产摘要（本地下载又核了一遍），登记在 `site.test.mjs` 的 `RELEASE_FACTS` 里。版本号一变而没登记新值，测试会直接失败，发版时把首页和这张表一起改。

## 检查

```sh
node --test website/site.test.mjs
```

覆盖主题对比、原图回退、导航锚点、本地资源引用与下载链接的版本一致性。

## GitHub Pages 部署

部署地址：<https://july-x.github.io/dsh-xlink/>，首次部署成功后可访问。仓库的 Pages 发布源选择 GitHub Actions；`.github/workflows/website-pages.yml` 在 `main` 分支的 `website/` 或工作流文件变更时运行测试并发布 `website/`，也可以手动运行。只有网站目录会作为 Pages 制品上传，目录内的文件均可公开访问。

## Cloudflare Pages 部署

在线地址：<https://dsh-xlink.pages.dev/>。Pages 连接 `July-X/dsh-xlink` 的 `main` 分支，推送后自动部署。配置为仓库根目录、构建命令 `exit 0`、构建输出目录 `website`；构建变量 `SKIP_DEPENDENCY_INSTALL=1` 避免安装桌面应用的依赖。

Cloudflare 的构建环境可以读取仓库，GitHub 应用权限覆盖授权的整个仓库；网站对外发布的是 `website/` 下的文件。Pages 默认也会公开预览部署，不要把密钥等私密内容放入网站目录。
