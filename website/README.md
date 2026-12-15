# dsh-xlink 宣传站

静态站点，直接打开 `index.html`，或在仓库根目录运行：

```sh
python3 -m http.server 8080 --directory website
```

然后访问 <http://localhost:8080>。`features.html` 是功能说明页；站点不依赖构建工具或外部资源。

## 当前首页（2026-12-15 定位改版）

- 定位一句话：**DSH 折腾党的版本管理器与插件急救箱**。首屏的标题、导语和三点差异（内核多版本、插件急救、用量账本）与根 README、GitHub About 说同一句。
- 首屏保留真实界面截图和明暗切换。下方四个「能核对的数」改为用户价值：⌈log₂ n⌉ 轮二分定位、90 天本地账本、0 行官方内核代码改动、2 套 dev / release 环境；每个都链到仓库里能核对的地方。
- 第二屏八步对照先讲版本、插件和账本，再讲起进程 / 端口 / Node 这些通用桌面壳能力。
- 下载区只挂**最新稳定版**（当前 v0.8.5，Windows x86_64 与 Intel macOS），并写明当前包范围、Apple Silicon 构建进度与未签名；`releases/latest` 只作为「测试版与全部 Release」的小链接。首页不再跟随 `package.json` 的预发布版本号。
- 首页自带内联样式，不引用 `style.css`、`site.js`、`demo.js`；`features.html` 仍用这三个文件。
- 2026-12-08 第一版首页的四数字（安装包体积、提交次数、环境组合数、账本天数）与旧文案已被这版替换；旧截图与改动记录在 `docs/website-preview/`。

2026-12-15：定位、首屏、八步对照与下载入口改版；网站测试接入 `check:js`。下载区此前一直跟着 `package.json` 的预发布版本走，现在只指向最新稳定版。

## 首页主标题

首页主标题是「DSH 折腾党的版本管理器与插件急救箱」（标记里分两行）；首屏导语是「内核随便装、切、回滚；插件坏了能定位；用量 90 天一本账。」

`site.test.mjs` 会把首页 `<h1>` 的文字去掉标签与空白后和本页比对，改文案时两处一起改。

## 界面图

七张界面图基于真实 Vue 管理面板渲染：概览、插件和记忆各含明暗两种主题，另有 MiniMax 深色概览。窗口为 1040×748 CSS 像素、2× 缩放；使用公开虚构的桌面桥响应和示例数据，不读取用户数据。截图由 Windows Edge 模拟 macOS 外观生成，不是 macOS 原生截图或后端功能验收。两种主题使用同一组示例数据。复现步骤见 [截图脚本说明](../scripts/website-preview/README.md)，前后对比见 [网站改动记录](../docs/website-preview/README.md)。功能描述以当前源码与对应专题验收状态为准，未发布的 main 改动可能与下载包不同。

## 下载链接与版本

下载区只挂最新稳定版：当前指向 `desktop-v0.8.5` 的 Release 资产（Windows 安装包与 Intel macOS 磁盘映像），另有一个小链接指向 `releases/latest` 列测试版与全部资产。发新稳定版时更新 `index.html` 的版本号、资产链接、首页体积和 `site.test.mjs` 的 `RELEASE_FACTS`。

`site.test.mjs` 从 `RELEASE_FACTS` 里取最高的无预发布后缀版本作为站点版本，所以预发布不会改变首页下载入口。首页只写安装包体积，不写字节数与校验值；登记事实用 Release 资产摘要里的实际字节数（当前为 11552108 与 15040379，显示为 11.0 MB 与 14.3 MB）。Apple Silicon 构建已接入发布流程，下一次稳定版起会有 `aarch64` DMG 与 updater 包；尚未在 M 系列实机验收。

## 检查

```sh
node --test website/site.test.mjs
```

覆盖主题对比、原图回退、功能页灯箱、首页截图替代文本、导航锚点（页内与跨页）、本地资源引用、下载链接指向最新稳定版、平台限制提示、首屏定位和首页安装包体积。

## GitHub Pages 部署

部署地址：<https://july-x.github.io/dsh-xlink/>，首次部署成功后可访问。仓库的 Pages 发布源选择 GitHub Actions；`.github/workflows/website-pages.yml` 在 `main` 分支的 `website/` 或工作流文件变更时运行测试并发布 `website/`，也可以手动运行。只有网站目录会作为 Pages 制品上传，目录内的文件均可公开访问。

## Cloudflare Pages 部署

在线地址：<https://dsh-xlink.pages.dev/>。Pages 连接 `July-X/dsh-xlink` 的 `main` 分支，推送后自动部署。配置为仓库根目录、构建命令 `exit 0`、构建输出目录 `website`；构建变量 `SKIP_DEPENDENCY_INSTALL=1` 避免安装桌面应用的依赖。

Cloudflare 的构建环境可以读取仓库，GitHub 应用权限覆盖授权的整个仓库；网站对外发布的是 `website/` 下的文件。Pages 默认也会公开预览部署，不要把密钥等私密内容放入网站目录。
