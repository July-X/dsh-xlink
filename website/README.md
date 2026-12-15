# dsh-xlink 宣传站

静态站点，直接打开 `index.html`，或在仓库根目录运行：

```sh
python3 -m http.server 8080 --directory website
```

然后访问 <http://localhost:8080>。`features.html` 是功能说明页；站点不依赖构建工具或外部资源。

2026-12-08 首页改版（v0.8.3-rc.3）：

- 首页改成两屏：首屏是真实界面截图加四个能核对的硬数字，第二屏是「裸装 DSH vs 用 dsh-xlink」的八步对照表，末尾是下载区。
- 首页自带内联样式，不再引用 `style.css`、`site.js`、`demo.js`；`features.html` 继续用这三个文件，站点外观没变。
- 首屏截图用的是仓库里的 `assets/overview-dark.webp` 与 `assets/overview-light.webp`，页面加载后按 3.2 秒切换明暗主题；系统开了「减少动态效果」时不切换，数字也不滚动。
- 四个硬数字是 Windows 安装包体积、仓库提交次数、要编过的环境组合数、本地 token 账目天数。每个数字都带出处链接，指向仓库里能核对的那一处。
- 下载入口只有两个平台安装包加一行体积，其余 Release 资产用一个不显眼的小链接指到 `releases/latest`。

2026-12-07 那一版首页（首屏回放、概览明暗对比滑块、功能八段、发布板块与 FAQ）已被上面这版替换；`features.html` 仍沿用当时的暗色终端风。

2026-12-12：发布事实、下载链接与安装包体积更新到 v0.8.4-rc.3；界面图仍是 2026-12-07 重做时的版本。

2026-12-15：下载链接、发布事实与安装包体积更新到 v0.8.6-rc.1；网站测试接入 `check:js`，以后 `package.json` 版本变了也会跑。

## 首页主标题

首页主标题是「DeepSeek Harness 的桌面外壳」，副标题是「起进程、记端口，这些事它替你做」，首屏导语是「内核跑起来之后，剩下的事都在这个窗口里。」

`site.test.mjs` 会比对主标题与本页是否一致，改文案时两处一起改。

## 界面图

七张界面图基于真实 Vue 管理面板渲染：概览、插件和记忆各含明暗两种主题，另有 MiniMax 深色概览。窗口为 1040×748 CSS 像素、2× 缩放；使用公开虚构的桌面桥响应和示例数据，不读取用户数据。截图由 Windows Edge 模拟 macOS 外观生成，不是 macOS 原生截图或后端功能验收。两种主题使用同一组示例数据。复现步骤见 [截图脚本说明](../scripts/website-preview/README.md)，前后对比见 [网站改动记录](../docs/website-preview/README.md)。功能描述以当前源码与对应专题验收状态为准，未发布的 main 改动可能与下载包不同。

## 下载链接与版本

下载入口指向 `desktop-v0.8.6-rc.1` 的 Release 资产（Windows 安装包与 Intel macOS 磁盘映像），另有一个链接指向 `releases/latest`。桌面发布成功后，再更新 `index.html` 中的版本号与资产链接；`node --test website/site.test.mjs` 会将站点版本与 `package.json` 对照。

首页只写安装包体积，不写字节数与校验值。同步官网时，将 Release 资产摘要里的实际字节数（本次为 11561007 与 15087561）登记到 `site.test.mjs` 的 `RELEASE_FACTS`，再更新首页显示值。

## 检查

```sh
node --test website/site.test.mjs
```

覆盖主题对比、原图回退、功能页灯箱、首页截图替代文本、导航锚点（页内与跨页）、本地资源引用、下载链接的版本一致性和首页安装包体积。

## GitHub Pages 部署

部署地址：<https://july-x.github.io/dsh-xlink/>，首次部署成功后可访问。仓库的 Pages 发布源选择 GitHub Actions；`.github/workflows/website-pages.yml` 在 `main` 分支的 `website/` 或工作流文件变更时运行测试并发布 `website/`，也可以手动运行。只有网站目录会作为 Pages 制品上传，目录内的文件均可公开访问。

## Cloudflare Pages 部署

在线地址：<https://dsh-xlink.pages.dev/>。Pages 连接 `July-X/dsh-xlink` 的 `main` 分支，推送后自动部署。配置为仓库根目录、构建命令 `exit 0`、构建输出目录 `website`；构建变量 `SKIP_DEPENDENCY_INSTALL=1` 避免安装桌面应用的依赖。

Cloudflare 的构建环境可以读取仓库，GitHub 应用权限覆盖授权的整个仓库；网站对外发布的是 `website/` 下的文件。Pages 默认也会公开预览部署，不要把密钥等私密内容放入网站目录。
