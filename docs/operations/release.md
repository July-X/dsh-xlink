# 发布流水线

`.github/workflows/desktop-release.yml` 负责生成并发布 macOS（Intel）与 Windows x86_64 安装包；Apple Silicon（arm64）构建暂时注释关闭。不增加 Linux / Ubuntu runner、制品或文案。发布只接受已推送且位于 `main` 上的 `desktop-v<version>` tag；手动 dispatch 也必须从 `main` 发起，并已有指向该 commit 的正确 tag。

发布仍是**全量门禁**：发版前本地完整执行 `npm run check`，`desktop-release.yml` 的 `quality-js` / `quality-rust` 保留完整全量命令（`pnpm run check:js`、`npm run check:rust:fmt`、`npm run check:rust:tests`），不因变更范围缩减。日常 `desktop-ci.yml` 是变更感知的增量门禁（`scripts/test-impact.mjs`，只跑变更命中范围），不能替代这里的全量检查。

## 发布操作

明确要求发布即授权版本更新、检查、提交和推送，无需逐步再次确认。开发任务默认仅本地提交；没有发布或推送指令时不推远端。提交只暂存本次改动文件，提交前检查暂存区，避免卷入并行会话改动。

1. 同步 `package.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml` 三处版本，准备发版正文。
2. 在待发布代码上完整执行一次 `npm run check`；发布 commit 必须全绿，不手工拼判据替代门禁。
3. 检查 `git log --oneline origin/main..HEAD`，向用户报告将推的提交、作者、变更内容及尚未实机验证的风险，并说明 tag push 会触发发布。
4. 提交并推送 `main`，在刚推送的 commit 上创建 tag，再推 tag 自动触发流水线：

   ```sh
   git fetch origin main --no-tags
   git tag desktop-v<version> <main-commit>
   git push origin desktop-v<version>
   ```

创建或更新 tag 后不再手动 dispatch 同一版本。手动 dispatch 只用于已有正确 tag、没有同版本 Run 正在执行的情况；不要借它创建缺失 tag。

 若刚改了 Rust 依赖或工具链，可以先把准备工作合入 `main`，待 macOS（Intel）缓存预热完成再切版本打 tag；这不是发布门禁，也不替代本地检查。

### 同版本失败重试

先查失败 job 再修复。新 commit 重发同版本前，查询 `gh api repos/July-X/dsh-xlink/releases/tags/<tag>`，确认尚无已发布的正式 Release；正式发布过的 tag 不得删除或移动。仅失败且未正式发布时，删除远端旧 tag（`git push origin :refs/tags/desktop-v<version>`），在新的已推送 `main` commit 上重建并推送，自动触发新 Run。手动 dispatch 不能绕过 tag 与 `$GITHUB_SHA` 一致性检查。

## 上游 DSH 内核的兼容性门禁（建议）

- 不要把运行时补出的默认值写入用户补丁。移除配置字段前，内核应在 schema 校验前识别并干净迁移已经持久化的无副作用默认值（如 Agent Loop 的 `agents: []`）。遇到非空值应保留原配置，报出字段、来源文件和迁移办法；不要静默吞掉用户声明。
- 提升内核候选到公开渠道前，在 Windows 和 macOS 上用**待发布的确切 npm 制品**跑两份隔离 Web profile：空白配置和前一受支持版本实际写出的存量补丁。核对合成配置保留用户设置、必需插件启用，再等启动审计成功后的就绪信号；端口监听或 401/404 不算通过。用旧字段重新注入做一次负例，验证门禁能拦截已监听但必需插件失败的进程。

## 发布说明落在哪

**GitHub Release 的正文是固定模板**——`scripts/generate-updater-manifest.mjs` 的 `releaseNotes()` 写死「支持平台 + 使用方式」，同时写进 Release 正文与 `latest.json` 的 `notes`（管理面板的更新横幅只显示版本号，不展示这段正文）。它**不是**逐版的变更清单：模板是脚本常量，流水线也不会去读 commit。

真正的发布说明写在**发版 commit 的正文**里（`chore(release): v<版本>`）。两边分工：commit 正文给维护者与 git 历史，模板只承载长期不变的平台与使用说明。

写发版正文时**别漏本版特有的「用户必须自己动手」提醒**。

## 时序

1. `preflight` 在 Intel macOS runner 上校验来源 commit、tag 格式，以及**三处**版本一致性：`package.json`、`src-tauri/tauri.conf.json`、**`src-tauri/Cargo.toml`**。第三处不能漏：Cargo 的 `version` 是 `CARGO_PKG_VERSION` 的来源，而 `releases.rs` 把它当对外 User-Agent（`dsh-xlink/<版本>`），漏同步会让外壳向 npm registry / GitHub 自称另一个版本。
2. `quality-js`、`quality-rust` 与两个平台的 `build` 在预检通过后并行启动。前两者分别执行 JavaScript / 轻量协议夹具 / UI 门禁与 macOS Rust 格式 / 测试 / Clippy，`quality` 保留 `Quality gates` 名称并要求两者都成功，失败、取消或跳过不会变成绿色。构建矩阵当前保留 `macos-intel`（`x86_64-apple-darwin`）与 Windows（`windows-latest`）；`macos-arm64`（`aarch64-apple-darwin`）因 `macos-15` runner 分配超时已暂时注释关闭。`macos-intel` 仍在 `macos-15`（Apple Silicon arm64）runner 上交叉编译，发布里的 `quality-rust` 也跑在 `macos-15` 上，`max-parallel: 2`。`desktop-ci.yml` 的 `quality-rust` 同样在两个 macOS runner 上运行，但按 `scripts/test-impact.mjs` 的变更范围执行定向测试并在命中时跑 Clippy，不再每次全量。
3. 平台 `build` 只执行签名构建并上传 Actions artifact，不创建或修改 GitHub Release。这样质量检查不会留下半成品，各平台也不再争用同一份 `latest.json`。
4. `publish` 只在预检、质量门禁和两个平台构建全部成功后运行。它下载两个 artifact，校验五个安装/更新文件各有且只有一份（Intel 的 DMG、updater 包及签名，Windows 安装包及签名），由 `scripts/generate-updater-manifest.mjs` 生成 `latest.json`，再一次性上传全部资产。

   `macos-arm64` 构建已暂时注释关闭，`releaseNotes()` 会在固定 Release 正文与 `latest.json` 的 `notes` 中写明当前不提供 Apple Silicon 包；恢复构建时需同步矩阵、资产数量、清单脚本与测试。
5. 新 Release 先以 draft 形式接收完整资产，上传结束后才转换为正式 release；最终 `draft=false`、`prerelease=false`，因此 `releases/latest/download/latest.json` 在发布完成时才对用户可见。
6. 端到端校验分两段：**draft 阶段**（`Normalize draft assets before publishing`，在转正之前）读回 Release 的真实资产 id 与 name，删除计划外资产并断言恰好 6 个且逐名吻合；**转正之后**（`Verify published release`）再拉取更新端点，断言它报告的版本就是本次发布的版本、且每个平台资产都能以 HTTP 200 下载。后者才是「用户到底能不能收到更新」的唯一端到端检查——资产数量断言放在转正前，是为了在 Release 还是 draft 时就能发现上传漏项而不必先把它公开。

`publish` 要求 tag 已存在且与发布 commit 一致，仅复用对应的 draft Release，正式 Release 会直接拒绝覆盖。版本文件未同步、tag 缺失 / 不匹配 / 不在 `main`，或任一构建产物缺失都会在发布前失败。构建用 `TAURI_SIGNING_PRIVATE_KEY` 给更新制品签名。

## 并发与版本单调性

- **发布串行化**：workflow 使用固定的 `concurrency` 组（`group: desktop-release`），因此 tag push 与手动 dispatch 不会并行跑两条流水线。以 `github.ref` 分组时二者属于不同组，同一版本可以并发构建，后启动的那条会在 `Create or reuse release` 步骤上撞车失败——白烧一次整轮构建。
- **版本单调性守卫**：`preflight` 会拉取线上 `releases/latest/download/latest.json`，断言待发布版本**严格大于**它报告的版本，否则直接失败。原因是 GitHub 的 `releases/latest` 取「最近创建的非 draft 非 prerelease release」，而不是 semver 最大值：给旧线发一个 hotfix 会让端点后退，而 Tauri 只在 `release.version > current_version` 时提示更新，已经装上新版本的用户从此静默收不到任何更新。新旧版本由共享脚本 `scripts/check-release-version.mjs` 按严格 SemVer 校验并比较；字段必须为字符串，不接受前导 `v`、空白、非法前导零或缺失的版本段。数字标识精确比较，数字预发布标识低于文本标识，build 元数据不构成版本升级。首次发布也先校验待发版本格式；只有更新清单和最新正式 Release 均返回 404 才跳过线上版本比较，已有正式 Release 缺少清单、版本损坏或查询失败时拒绝发布。
  首次发布确认由 `scripts/confirm-first-release.mjs` 完成。脚本使用 `GITHUB_TOKEN` 访问 GitHub API（应用程序接口），避免耗尽持续集成 runner 共用出口 IP 的未认证配额。收到 403 时会提示检查限流或令牌权限，只有收到 404 才确认没有正式 Release。
- **供应链**：workflow 中所有 `uses:` 都固定到 40 位 commit SHA（后缀注释是对应版本，由 Dependabot 负责升级）。build job 会把更新签名私钥放进构建步骤的环境，一个被投毒或被重指 tag 的第三方 action 足以读走私钥，从而为任意载荷签名。升级路径写在 `.github/dependabot.yml`（github-actions / npm / cargo 三处，次要与补丁版本合并成 PR，主版本单独成 PR）；固定的 SHA 不会被任何东西自动推进，因此 `scripts/check-invariants.mjs` 会同时校验「全部 `uses:` 固定到 SHA」与「`.github/dependabot.yml` 存在且覆盖 github-actions」——少了后者，这条策略就只是文字。

## 缓存与构建

- `setup-node` 为 pnpm store 建立缓存，依赖使用 `pnpm install --frozen-lockfile --prefer-offline`。
- `Swatinem/rust-cache@v2` 的未签名 macOS Rust 质量检查统一使用 `ci-${runner.os}-${runner.arch}`，让日常 CI 在可信 `main` 保存的缓存可供发布质量检查恢复。轻量协议夹具使用独立 `protocol-fixture-*` key，只缓存其独立依赖图；签名构建保持原有 `release-*` key，不与质量检查共享编译缓存。工具链、清单、锁文件和相关环境仍由 action 纳入缓存键。
- [macOS 缓存预热](../../.github/workflows/desktop-release-cache.yml) 仅在 `main` Rust 工具链、Cargo 依赖、Cargo 配置或发布 workflow 变更时触发；纯前端依赖升级不再单独申请 Mac runner。它在 `macos-15`（Apple Silicon）上为 `x86_64-apple-darwin` target 预热（交叉编译；`aarch64-apple-darwin` 条目暂时注释关闭），用与签名构建相同的 runner、Rust 缓存配置和锁定的 Tauri 发布编译；精确命中时跳过编译，前缀命中时复用已有依赖并补齐缓存。它不读取签名密钥、不打包、不上传制品，缓存也不保存应用自身的编译产物；发版仍从 tag 对应的源码重编应用。
- `macos-intel` target 使用 arm64 runner 交叉编译，Rust 缓存键用 `release-${{ runner.os }}-${{ matrix.target }}` 按 target 区分。`macos-15-intel` runner 排队更久、同一份壳的 release 编译实测 9～20 分钟，而 arm64 上约 5 分钟。首次启用交叉编译前先让 `main` 上的 `Warm macOS release cache` 跑完（或手动 `gh workflow run desktop-release-cache.yml --ref main`），再打 tag；否则 x86_64 依赖会在发布 job 里现编。
- Rust 缓存仍只在 `main` 分支保存。PR 可以恢复允许的主分支缓存，但不保存；tag 可恢复默认分支上的匹配缓存，不保存只对本 tag 可见的新缓存。没有匹配键时正常冷构建，不把精确命中和前缀回退命中混为一谈。
- `src-tauri/Cargo.toml` 使用 `lto = "thin"` 与 `codegen-units = 16`。这比完整 LTO 与单 codegen unit 更适合 CI 冷构建，同时保留 release 优化。
- artifact 使用零压缩上传。DMG、tar.gz 和安装包本身已经压缩，减少 runner 上的重复压缩时间。
- 新增 `bundle.resources` 目录时确认全新 checkout 能生成；所有会编译桌面壳的 job 先运行资源生成步骤（内置插件用 `npm run prep:builtin`）。独立 Rust job 不安装前端依赖，只用 Node 生成内置资源与最小 `frontendDist`；真实 UI 构建和预算仍由并行 JavaScript job 完整验证。接线规则由 `scripts/dev-builtin.test.mjs` 检查，不能依赖本机已有资源。细节见[开发验证](development.md#门禁与反向验证)。

缓存收益取决于默认分支是否已有匹配条目、lockfile、Rust 工具链与 runner 是否一致；签名构建仍可能冷启动。并行 job 也会增加调度开销与同时占用的 runner 数，不能仅凭结构推算提速比例。对比须记录相同应用代码 / 工具链 / runner / 缓存状态下的冷缓存与至少三次热缓存、各 job 耗时和端到端耗时；历史不同 commit 的运行只能作参考。runner 排队、缓存服务和网络波动不属于 workflow 可控的构建时间。

## updater 文件

以[清单生成器](../../scripts/generate-updater-manifest.mjs)和[资产规范化脚本](../../scripts/normalize-release-assets.mjs)为准。当前发布只产出 Intel macOS 与 Windows，生成器写入 `darwin-x86_64*` 与 `windows-x86_64*` 平台键；存在 `aarch64` 制品时仍会追加 `darwin-aarch64*` 兼容键。每个 macOS 架构的 generic / `-app` 两个平台键是同一制品的兼容别名，Windows 也有 generic / `-nsis` 两键。排查清单失败时，先对照脚本报错和实际上传的文件名；不要手工改清单掩盖制品问题。

## 更新通道

桌面端有稳定版 / 测试版两条通道，客户端按设置读取不同清单：

- **测试版**：`releases/latest/download/latest.json`，即最近一次发布（当前流水线把每次发布都设为正式 release，`draft=false`、`prerelease=false`）。
- **稳定版**：`releases/download/desktop-stable/latest.json`。`publish` 末尾的 `Update stable channel manifest` 步骤只在版本号**不带预发布后缀**时运行：首次创建 `desktop-stable` release（`prerelease=true`，只带 `latest.json`），之后每次用 `gh release upload --clobber` 覆盖同一资产，并轮询固定 URL 直到它报告本次版本（最多 5 次 × 10 秒）。标记 prerelease 是为了不顶掉 `releases/latest`，网站下载入口与预检的版本单调性仍指向带版本的正式 release。

稳定通道的第一次可用清单在**本机制上线后的第一次正式版发布**时生成；更早的正式版不会被追溯补进通道。若要让当前最新正式版立即进入稳定通道，需要手动创建 `desktop-stable` release 并上传该版本的 `latest.json`（这是远程发布动作，不在开发提交里执行）。稳定版清单缺失时客户端按“没有更新”处理。

## 系统代码签名与公证（当前不启用）

2026-11-01 用户决定不采购正式代码签名证书，发布继续沿用现有 GitHub Actions workflow，只做 Tauri 的 **updater 制品签名**（`TAURI_SIGNING_PRIVATE_KEY`，见上），**不做操作系统代码签名、公证或 stapling**。README 与排障页里 SmartScreen / Gatekeeper 可能提示「来源未受信任」的说法仍然准确。

**macOS 15+ 的局域网传输是这项决定的例外后果**：本地网络隐私只跟踪系统能识别签名的应用，未签名发行包不会弹授权框、TCP 直连会被系统直接拒绝（UDP 发现仍能收到回应）。因此要让局域网传输在 macOS 发行版可用，必须先接入 Developer ID 签名；在此之前面板会显示原因，并提供「在终端中重新启动」的临时入口。下表保留为将来若采购证书时的可选接入清单，不是当前发布的阻塞项。

### 本地自用免费签名（不用于发布）

没有 Developer ID 时，可以用免费 Apple Development 证书只为本机已安装的应用重签，让 macOS 的本地网络授权能跟踪到稳定身份：

```sh
./scripts/sign-macos-local.sh
# 或在 Finder 双击 scripts/sign-macos-local.command
```

脚本会自动选择 Apple Development 身份、补装 Xcode 内置的 WWDR G3 中间证书、清掉中断留下的 `.cstemp`，然后签名并校验。签名后完全退出应用再重开；如仍被「本地网络」拦截，在系统设置里把 dsh-xlink 关闭再打开。每次更新覆盖应用后都要重跑。该签名只适合自用，公开发行仍需 Developer ID + 公证。

| 目标 | 需要的资源 | 当前状态 |
| --- | --- | --- |
| Windows x64 应用与 NSIS 安装包 | Authenticode 代码签名证书及私钥（或 Azure Trusted Signing 的账户 / 证书配置）；证书主体、指纹、有效期与续期负责人 | 未提供；`tauri.conf.json` 没有 `certificateThumbprint`，workflow 没有 `signtool` 步骤 |
| macOS（当前发布仅 Intel）`.app` 与 `.dmg` | Apple Developer Program 的 Developer ID Application 证书与私钥、Team ID；notarization 凭据（App Store Connect API key 或 Apple ID + app-specific password） | 本机 keychain **0 valid identities**；CI secrets 只有 updater 两项；workflow 没有 `codesign` / `notarytool` / `stapler` 步骤 |
| CI 注入与责任人 | 凭据作为受控 secrets 注入（不入库、不进入构建日志）；发布编排和 JS/协议校验使用 `ubuntu-latest`；原生发布仍使用 `macos-15`（Apple Silicon，交叉编译 Intel 包）与 `windows-latest` | 仓库 Actions secrets 当前只有 `GITHUB_TOKEN`、`TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`；证书归属、续期负责人与首次启用日期未登记 |

将来接入时的顺序：先签应用与安装包 → macOS notarize 与 staple → 生成最终分发归档 → 再生成 updater 签名与 `latest.json`；被签名 / 摘要覆盖的字节此后不得修改。最终候选产物需要跑 `codesign --verify --deep --strict`、`spctl --assess`、`xcrun notarytool` / `stapler validate`，以及 Windows 的 `signtool verify /pa /all`（或 `Get-AuthenticodeSignature`），并核对 updater `.sig`、`latest.json` 与同一批字节。首次建立或更换签名身份的兼容影响（已安装用户、SmartScreen / Gatekeeper 信誉）必须单独记录，不能宣称签名会立刻消除所有提示。

## 资产维护

最终资产共 6 个：Windows 安装包及签名；Intel 一份 macOS DMG、updater 包及签名；`latest.json`。恢复 Apple Silicon 构建后共 9 个。先有正确 tag 再创建 Release，避免 `untagged-*`。

操作草稿资产使用 Release ID，不依赖 tag 查找或上传。API 路径：

| 操作 | 路径 |
| --- | --- |
| 列表 | `GET /repos/{owner}/{repo}/releases/{release_id}/assets` |
| 删除 | `DELETE /repos/{owner}/{repo}/releases/assets/{asset_id}` |
| 上传 | `https://uploads.github.com/repos/{owner}/{repo}/releases/{release_id}/assets` |

上传使用 `Content-Type: application/octet-stream` 和文件输入，不发到普通 `api.github.com` 上传地址。

## 排障与发布后验证

跟踪状态用 `gh run watch <run-id> --exit-status --interval 15 --compact`，不自写轮询循环。失败后先取具体 job 日志：

```sh
gh run view <run-id> --job <job-id> --log-failed
```

- 质量 job 失败时，构建 job 可能已经完成，但 `publish` 会保持跳过，不会创建正式 Release。
- 如果构建变慢，查看 `Cache Rust release dependencies`、`Install JavaScript dependencies` 和 Cargo 的 `Finished release profile` 耗时，区分冷启动、编译和 runner 排队。当前缓存 action 会排除工作区包的版本号；Rust 依赖变化时，若环境前缀不变，仍可复用旧缓存里的兼容依赖。缓存被淘汰或 runner 自带工具链更新导致环境键变化时，可在打 tag 前运行 `gh workflow run desktop-release-cache.yml --ref main`。待预热步骤完成且日志显示缓存保存成功或已有精确命中后再发版。
- 如果 `latest.json` 生成失败，先检查 artifact 中 Intel 是否有一份 `_x64` 的 `.dmg`、`.app.tar.gz`、`.app.tar.gz.sig`，以及 `*-setup.exe` 与 `*-setup.exe.sig`，且文件名都带当前版本（恢复 arm64 后按架构各一份）。
- 如果 updater 返回 404，确认最终 Release 是正式 release，且 `latest.json` 已与六个资产一起上传；不要把 `draft` 或 `prerelease` 留为 true。

完成后核对 Release、tag 和 updater 端点，确认版本与资产一致：

```sh
gh api repos/July-X/dsh-xlink/releases/tags/desktop-v<version>
gh api repos/July-X/dsh-xlink/git/ref/tags/desktop-v<version>
curl -fsSL https://github.com/July-X/dsh-xlink/releases/latest/download/latest.json
```
