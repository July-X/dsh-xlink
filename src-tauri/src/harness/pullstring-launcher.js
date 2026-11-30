/**
 * 初始化脚本，注入到外壳拥有的三个本地 webview 中：
 *
 * - `open_harness`（dsh web 工作台 webview，由内核通过
 *   `http://127.0.0.1:<port>` 提供）。
 * - `open_mcode_workbench`（MiniMax Code Web 工作台 webview，同样由内核通过
 *   `http://127.0.0.1:<port>` 提供；与 dsh 工作台同一个 origin 形状，URL 上
 *   分不出来，所以建窗链 `mcode_window.rs` 先注入
 *   `window.__DSH_SHELL_SURFACE__ = "mcode"` 让本脚本认出这一面）。
 * - `open_official_chat` 的 strip webview（标签 `official-chat-strip`，
 *   渲染标签栏的本地 SPA 路由 `index.html?chatstrip=1`）。灯与 strip
 *   同一 HWND 共存，是一个紧凑的 24x38 台灯，正好嵌入 38px 的天然标签栏高度。
 *
 * 三个 webview 都保留 `window.__TAURI__` 不动 —— 它们的 IPC 接口都不会被
 * 阉割 —— 因此灯可以直接与全局对象通信，注入脚本只需处理 chrome 几何，
 * 无需处理指纹防御。
 *
 * 拉动（点击）绳子会点亮灯泡，并通过 `focus_main_shell` 命令把外壳的主
 * 管理窗口带到前台。控件通过 `window.__TAURI__.core.invoke`（tauri.conf.json
 * 设置了 `withGlobalTauri: true`）与外壳通信，因此不需要页面侧端点。
 *
 * 为什么由外壳注入而非随内核一起发布：内核是已发布的 npm 制品
 * （`@deepseek-ai/dsh@<ver>` / `@minimax-webui/minimax-code@<ver>`），而回到
 * 外壳管理面板的快捷方式是外壳的 chrome，而不是页面内容。official-chat 的
 * 内容 webview（DeepSeek / MiniMax）属于第三方源，我们无法向其中注入脚本；
 * 灯本身属于窗口级 chrome，位于外壳拥有的 strip webview 上。
 *
 * 三个表面，三套锚点与配色：
 *
 * - dsh web 工作台：绳色取**顶部光带在接触点上的渐变色**（光带脚本暴露同一份
 *   渐变，取不到时退回品牌蓝 #4D6BFE；2026-11-20 用户要求，此前是黑 / Gitea 绿），
 *   位于 left:200px，恰好落在侧栏折叠按钮旁；点亮后的灯泡 / 灯丝 / 光晕走
 *   DeepSeek 主题蓝 (#4D6BFE)（2026-11-15 用户要求，此前是暖黄）。
 *
 * - MiniMax 工作台：绳同样取光带在接触点上的渐变色（退路是品牌粉 #ed94bd，
 *   与外壳的 `--experimental` 品牌粉同源），点亮后的灯光也走粉色调（深色粉光 /
 *   浅色深粉），挂在 rail 右缘内侧、紧挨「收起导航栏」按钮；rail 收起时随
 *   `--webui-rail-width` 一起左移（锚点用 CSS 变量算，不靠脚本轮询）。
 *
 * - official-chat strip：DeepSeek 蓝色绳 (#4D6BFE)，位于 right:12px，
 *   镜像到右边 —— strip 右侧没有其他内容会与之冲突，镜像到右可以让灯
 *   在 strip 标签按钮数量变化时始终保持可见。
 */
(function () {
  // Tauri 会在每个 frame 中运行初始化脚本；该控件只属于顶层页面 —— 没有这
  // 道守卫，工作台里的 iframe 会自己挂载一个灯，并对每个嵌套文档重复绘制
  // 图标。strip 页面是单一文档，因此这里的守卫对它是无害的空操作。
  if (window.top !== window.self) {
    return;
  }

  // 表面选择：official-chat strip webview（在 `?chatstrip=1` 加载）使用
  // DeepSeek 蓝色的右侧 chrome；MiniMax 工作台由建窗链先写
  // `window.__DSH_SHELL_SURFACE__ = "mcode"`（它和 dsh 工作台同为 loopback
  // origin，URL 上分不出来）；其余（dsh 工作台）走黑色绳的左侧锚点，
  // 紧贴侧栏折叠按钮。保留对旧的 `chatlauncher=1` 的检查，对陈旧 URL
  // 仍是无害的，而当前 official-chat 的 chrome 由 strip webview 持有。
  var search = window.location.search;
  var isOfficial =
    search.indexOf("chatstrip=1") !== -1 ||
    search.indexOf("chatlauncher=1") !== -1;
  var isMcode = !isOfficial && window.__DSH_SHELL_SURFACE__ === "mcode";
  var PALETTE = isOfficial
    ? {
        cord: "#4D6BFE",
      }
    : isMcode
      ? {
          cord: "#ed94bd",
          litFill: "#ffb8d9",
          litStroke: "#ffd6e8",
          litFilament: "#b23a78",
          litGlow: "rgba(255, 138, 192, 0.9)",
        }
      : {
          // 取不到光带渐变时的退路：顶部光带的品牌蓝（正常情况由光带脚本的
          // 取色函数按接触点染绳，见下方 tintCord）。
          cord: "#4D6BFE",
          // 点亮后的灯光走 DeepSeek 主题蓝（2026-11-15 用户要求；此前是暖黄）。
          litFill: "#4D6BFE",
          litStroke: "#A5B6FF",
          litFilament: "#E8EDFF",
          litGlow: "rgba(77, 107, 254, 0.9)",
        };
  // 官方对话窗口的拉绳灯挂在右侧边缘（right:12px，与原先的左侧 left:12px 镜像
  // 对称）；dsh web 工作台仍贴左侧 left:200px（在品牌 logo 右侧、侧栏折叠键旁）。
  // MiniMax 工作台的等价位置是 rail 右缘内侧、紧挨「收起导航栏」按钮：
  // rail 宽度由页面自己的 `--webui-rail-width`（240px / 收起 64px）表达，
  // 灯挂在 `[data-webui-shell]` 里继承这个变量，收起时自动跟着左移。
  // SVG（绳/底座/灯泡/灯丝）全部以 x=12 为中心左右对称，故仅切换锚定边即可，
  // 无需水平翻转图形。
  var SIDE = isOfficial ? "right" : "left";
  var ANCHOR = isOfficial
    ? "12px"
    : isMcode
      ? "calc(var(--webui-rail-width, 240px) - 26px)"
      : "200px";
  // 两种 variant：官方对话 strip 用 24x38 的紧凑小台灯（不撑高 strip），
  // 工作台（dsh / MiniMax）用 24x66 的传统拉绳灯（cord 38px + 螺丝底座 +
  // 大灯泡 + 灯丝），跟它们各自窗口的视觉语义匹配。
  var LAMP_VARIANT = isOfficial ? "desk" : "pull-string";
  // 两种 variant 的 pull 反馈幅度不一样：紧凑台灯只有 3px 才有
  // 比例感；老拉绳灯用 6px 看起来更"按下去"。
  var PULL_TRANSLATE_PX = LAMP_VARIANT === "desk" ? "3px" : "6px";
  // 灯所在的三个表面都有足够的高度容纳当前 variant 的 SVG：两个工作台都是
  // 占满窗口的 webview（顶部不会被裁切），official-chat strip 是天然的
  // 38px 标签栏高度（紧凑的 24x38 台灯正好嵌入）。三种情况下 `top: 0`
  // 都把绳锚定在视口顶部 —— 不论是较长的拉绳（pull-string variant）还是
  // 较短的拉链（desk variant） —— 都读作灯悬挂在 chrome 上。
  var TOP_PX = "0px";
  // 浅色主题判据：dsh 工作台由内核在 body 上写 `data-ds-dark-theme`；
  // MiniMax 工作台走自己的 `html.dark` class（0.1.7 / 0.1.8 同形）。
  var LIGHT_SELECTOR = isMcode ? "html:not(.dark)" : "body:not([data-ds-dark-theme])";
  // MiniMax 的 rail（侧栏）是它自己的 shell 容器；灯挂进这个容器才能继承
  // `--webui-rail-width`。dsh 工作台与 strip 仍直接挂在 body 上。
  var HOST_SELECTOR = "[data-webui-shell]";
  function lampHost() {
    if (!isMcode) {
      return document.body;
    }
    return document.querySelector ? document.querySelector(HOST_SELECTOR) : null;
  }

  var ROOT_ID = "dsh-shell-launcher";
  var STYLE_ID = "dsh-shell-launcher-style";
  var POPOUT_ATTR = "data-dsh-xlink-popped-out";
  // 两套 SVG —— 由 variant 决定挂载哪一套。
  // .dsh-launcher-shade / .dsh-launcher-stem 只在 desk 出现，
  // .dsh-launcher-filament 只在 pull-string 出现；下面的 buildCss
  // 只生成与当前激活 SVG 实际匹配的规则，因此我们永远不会为不在
  // DOM 中的元素发布 CSS 选择器。
  var SVG_DESK = [
    '<svg viewBox="0 0 24 38" width="24" height="38" aria-hidden="true">',
    /* 拉链（短，从 strip 顶部向下到灯罩）。 */
    '<line class="dsh-launcher-cord" x1="12" y1="2" x2="12" y2="5"/>',
    /* 灯罩（梯形：上窄下宽）。 */
    '<polygon class="dsh-launcher-shade" points="9,5 15,5 17,13 7,13"/>',
    /* 从灯罩下方露出的灯泡。 */
    '<circle class="dsh-launcher-bulb" cx="12" cy="14" r="2"/>',
    /* 灯杆。 */
    '<line class="dsh-launcher-stem" x1="12" y1="16" x2="12" y2="30"/>',
    /* 圆角底座。 */
    '<rect class="dsh-launcher-base" x="3" y="30" width="18" height="6" rx="1.5"/>',
    "</svg>",
  ].join("");
  // 工作台 variant 使用 66px 拉绳灯：更长的绳、螺丝底座、灯泡与灯丝
  // 适配更高的工作台 chrome。
  var SVG_PULL = [
    '<svg viewBox="0 0 24 66" width="24" height="66" aria-hidden="true">',
    /* 从顶部光带下沿（3px）悬挂下来的绳子：半透明的绳再叠在同样半透明的
       光带上会把交界处叠亮一圈，从光带下面开始才是连续的。 */
    '<line class="dsh-launcher-cord" x1="12" y1="3" x2="12" y2="38"/>',
    /* 绳子与灯泡相接处的螺丝底座。 */
    '<rect class="dsh-launcher-base" x="8.5" y="37" width="7" height="7" rx="1.5"/>',
    /* 灯泡玻璃罩。 */
    '<circle class="dsh-launcher-bulb" cx="12" cy="54" r="9.5"/>',
    /* 灯丝，点亮时可见。 */
    '<path class="dsh-launcher-filament" d="M9 52 q1.5 3 3 0 q1.5 -3 3 0" fill="none"/>',
    "</svg>",
  ].join("");
  var SVG = LAMP_VARIANT === "desk" ? SVG_DESK : SVG_PULL;

  function buildCss() {
    var rules = [
      // 原生壳在迁移成功或页面加载完成后同步标记；没有标记时默认隐藏。
      // 保留几何，绳色仍能按视口顶部的实际锚点采样。
      ":root:not([" + POPOUT_ATTR + "]) #" + ROOT_ID + " {",
      "  visibility: hidden;",
      "}",
      "#" + ROOT_ID + " {",
      "  position: fixed;",
      "  top: " + TOP_PX + ";",
      /* 锚定在 chrome 的转角。dsh web 工作台把灯挂在品牌 logo 右侧
         (left:200px)；MiniMax 工作台挂在 rail 右缘内侧（宽度读页面自己的
         `--webui-rail-width`，收起时自动跟着走）；official-chat strip 把灯
         镜像到右边 (right:12px)。
         普通的窗口尺寸变化不会影响这些锚点 —— 工作台侧栏是定宽的，
         strip 是天然的 38px 标签栏高度；每个 variant 的 SVG 都按尺寸
         适配（strip 上的 24x38 台灯，工作台上的 24x66 拉绳灯）。
         三个表面都把 `top` 设为 `0`，让绳锚定在视口顶部。 */
      "  " + SIDE + ": " + ANCHOR + ";",
      "  z-index: 2147483647;",
      "  pointer-events: none;",
      "}",
      "#" + ROOT_ID + " .dsh-launcher-btn {",
      "  pointer-events: auto;",
      "  display: block;",
      "  margin: 0;",
      "  padding: 0 6px;",
      "  border: 0;",
      "  background: none;",
      "  cursor: pointer;",
      "  transform-origin: 50% 0;",
      "  -webkit-tap-highlight-color: transparent;",
      "}",
      "#" + ROOT_ID + " svg {",
      "  display: block;",
      "  overflow: visible;",
      "  transition: transform 0.18s cubic-bezier(0.34, 1.56, 0.64, 1);",
      "  filter: drop-shadow(0 1px 2px rgba(0, 0, 0, 0.45));",
      "}",
      /* 绳色：官方对话蓝、MiniMax 粉、dsh 工作台黑（2026-11-20 用户要求；顶部
         光带已是 DeepSeek 蓝，绳不再跟品牌色同色）。颜色走变量，浅色档在样式表
         末尾统一覆盖（MiniMax 的亮粉在浅底上读不出；dsh 的黑两档通用）。 */
      "#" + ROOT_ID + " .dsh-launcher-cord {",
      "  stroke: var(--dsh-launcher-cord);",
      "  stroke-width: 2;",
      "  stroke-linecap: round;",
      "}",
      "#" + ROOT_ID + " .dsh-launcher-base {",
      "  fill: var(--dsh-launcher-base-fill);",
      "  transition: fill 0.18s ease;",
      "}",
      /* 调色板变量，默认使用在深色页面上仍可读出的半透明白色；
         样式表末尾的浅色模式覆盖会替换这些值。 */
      "#" + ROOT_ID + " {",
      "  --dsh-launcher-cord: " + PALETTE.cord + ";",
      "  --dsh-launcher-base-fill: rgba(255, 255, 255, 0.42);",
      "  --dsh-launcher-bulb-fill: rgba(255, 255, 255, 0.14);",
      "  --dsh-launcher-bulb-stroke: rgba(255, 255, 255, 0.55);",
      "  --dsh-launcher-filament-stroke: rgba(255, 255, 255, 0.35);",
      "  --dsh-launcher-lit-fill: " + (PALETTE.litFill || "#ffd45e") + ";",
      "  --dsh-launcher-lit-stroke: " + (PALETTE.litStroke || "#ffdf8a") + ";",
      "  --dsh-launcher-lit-filament: " + (PALETTE.litFilament || "#b45309") + ";",
      "  --dsh-launcher-lit-glow: " + (PALETTE.litGlow || "rgba(255, 212, 94, 0.85)") + ";",
      "}",
      "#" + ROOT_ID + " .dsh-launcher-bulb {",
      "  fill: var(--dsh-launcher-bulb-fill);",
      "  stroke: var(--dsh-launcher-bulb-stroke);",
      "  stroke-width: 0.8;",
      "  transition: fill 0.18s ease-out, stroke 0.18s ease-out, stroke-width 0.18s ease-out;",
      "}",
    ];

    // Variant 专属的选择器，在另一种 variant 的 SVG 上并不存在
    //（filament 只属于 pull-string，shade+stem 只属于 desk）。
    if (LAMP_VARIANT === "pull-string") {
      rules.push(
        "#" + ROOT_ID + " .dsh-launcher-filament {",
        "  stroke: var(--dsh-launcher-filament-stroke);",
        "  stroke-width: 1.2;",
        "  stroke-linecap: round;",
        "  transition: stroke 0.18s ease-out;",
        "}",
      );
    }
    if (LAMP_VARIANT === "desk") {
      rules.push(
        "/* 台灯的圆锥形灯罩：与灯泡相同的半透明玻璃，",
        "   配以较细的浅色描边，在深色 strip 上仍能读出清晰的形状。 */",
        "#" + ROOT_ID + " .dsh-launcher-shade {",
        "  fill: rgba(255, 255, 255, 0.18);",
        "  stroke: rgba(255, 255, 255, 0.55);",
        "  stroke-width: 0.8;",
        "  stroke-linejoin: round;",
        "  transition: fill 0.18s ease, stroke 0.18s ease, stroke-width 0.18s ease;",
        "}",
        "/* 灯杆是连接灯罩与底座的单条 1px 线。 */",
        "#" + ROOT_ID + " .dsh-launcher-stem {",
        "  stroke: rgba(255, 255, 255, 0.55);",
        "  stroke-width: 1;",
        "  stroke-linecap: round;",
        "  transition: stroke 0.18s ease, stroke-width 0.18s ease;",
        "}",
      );
    }

    // 拉动时：绳与灯身一起下移，松手回弹。紧凑的 38px 台灯下移 3px；
    // 较高的 66px 工作台灯下移 6px。
    rules.push(
      "#" + ROOT_ID + " .dsh-launcher-btn.dsh-launcher-pulled svg {",
      "  transform: translateY(" + PULL_TRANSLATE_PX + ");",
      "}",
    );

    // 点亮（点击切换）：灯发出光芒。两种 variant 共享相同的常亮语义
    //（无闪烁、无描边粗细跳变 —— 仅保持持续发光直到下一次点击），
    // 但点亮的具体表面不同：紧凑台灯会把灯罩、灯杆、底座、灯泡一起
    // 染成暖色，并叠加 12px 紧凑 + 24px 宽暖的 drop-shadow，让小图标
    // 也能读作真实光源；高挑的拉绳灯只点亮灯泡并把灯丝染成暖色
    //（它已经画得足够大，一圈暖色光晕就够了）。
    if (LAMP_VARIANT === "desk") {
      rules.push(
        "#" + ROOT_ID + " .dsh-launcher-btn.dsh-launcher-on .dsh-launcher-shade {",
        "  fill: rgba(255, 212, 94, 0.32);",
        "  stroke: rgba(255, 212, 94, 0.85);",
        "  stroke-width: 1.2;",
        "}",
        "#" + ROOT_ID + " .dsh-launcher-btn.dsh-launcher-on .dsh-launcher-bulb {",
        "  fill: #ffd45e;",
        "  stroke: #ffdf8a;",
        "  stroke-width: 1.2;",
        "}",
        "#" + ROOT_ID + " .dsh-launcher-btn.dsh-launcher-on .dsh-launcher-stem {",
        "  stroke: rgba(255, 212, 94, 0.7);",
        "  stroke-width: 1.2;",
        "}",
        "#" + ROOT_ID + " .dsh-launcher-btn.dsh-launcher-on .dsh-launcher-base {",
        "  fill: rgba(255, 255, 255, 0.55);",
        "}",
        /* 叠加：细微的景深阴影 + 12px 紧凑暖光 + 24px 宽幅柔光。 */
        "#" + ROOT_ID + " .dsh-launcher-btn.dsh-launcher-on svg {",
        "  filter: drop-shadow(0 1px 2px rgba(0, 0, 0, 0.45))",
        "          drop-shadow(0 0 12px rgba(255, 212, 94, 0.95))",
        "          drop-shadow(0 0 24px rgba(255, 180, 50, 0.55));",
        "}",
      );
    } else {
      // pull-string variant 点亮状态：灯泡与灯丝走 lit 调色板 —— DSH 是
      // DeepSeek 蓝光（2026-11-15 用户要求，此前暖黄），MiniMax 是品牌粉光
      //（2026-11-10 用户要求灯也偏粉色系）；整张 SVG 外加一圈同色
      // drop-shadow 光晕。
      rules.push(
        "#" + ROOT_ID + " .dsh-launcher-btn.dsh-launcher-on .dsh-launcher-bulb {",
        "  fill: var(--dsh-launcher-lit-fill);",
        "  stroke: var(--dsh-launcher-lit-stroke);",
        "}",
        "#" + ROOT_ID + " .dsh-launcher-btn.dsh-launcher-on .dsh-launcher-filament {",
        "  stroke: var(--dsh-launcher-lit-filament);",
        "}",
        "#" + ROOT_ID + " .dsh-launcher-btn.dsh-launcher-on svg {",
        "  filter: drop-shadow(0 1px 2px rgba(0, 0, 0, 0.45))",
        "          drop-shadow(0 0 10px var(--dsh-launcher-lit-glow));",
        "}",
      );
    }

    // 调用失败（例如 IPC 不可用）：灯泡改亮红色而非维持暖色，
    // 让坏的拉动无需打开开发者工具即可察觉。
    rules.push(
      "#" + ROOT_ID + " .dsh-launcher-btn.dsh-launcher-err .dsh-launcher-bulb {",
      "  fill: #ef4444;",
      "  stroke: #f87171;",
      "}",
      "#" + ROOT_ID + " .dsh-launcher-btn.dsh-launcher-err svg {",
      "  filter: drop-shadow(0 1px 2px rgba(0, 0, 0, 0.45)) drop-shadow(0 0 10px rgba(239, 68, 68, 0.85));",
      "}",
    );

    // 浅色模式（dsh 工作台用 body[data-ds-dark-theme] 标记深色主题，
    // 由 boot-theme.ts 在插件加载前写入，并由 ThemePresenter 之后维持；
    // MiniMax 工作台用 html.dark class，判据在 LIGHT_SELECTOR 里分叉）：
    // 默认是琥珀色玻璃与更深色的描边（官方对话 strip）；dsh 工作台在下面
    // 另有蓝色覆盖，MiniMax 再覆盖成粉色。chat 页面不会设置 data-ds 属性，
    // 所以这条规则依然经由 :not 生效——它在 chat 的白色表面上渲染也毫无
    // 问题。仅调色板变量发生变化，因此 hover/常亮 在不同主题下的优先级一致。
    var lightPalette = [
      "  --dsh-launcher-base-fill: #78716c;",
      "  --dsh-launcher-bulb-fill: rgba(245, 158, 11, 0.24);",
      "  --dsh-launcher-bulb-stroke: #a16207;",
      "  --dsh-launcher-filament-stroke: #92400e;",
      "  --dsh-launcher-lit-fill: #f59e0b;",
      "  --dsh-launcher-lit-stroke: #92400e;",
      "  --dsh-launcher-lit-filament: #92400e;",
      "  --dsh-launcher-lit-glow: rgba(245, 158, 11, 0.75);",
    ];
    if (!isOfficial && !isMcode) {
      // dsh 工作台的浅色主题：灯泡玻璃与点亮后的灯光都用 DeepSeek 蓝；
      // 白底上取深一档的描边（浅蓝在白色工作台上读不出来）。
      lightPalette.push(
        "  --dsh-launcher-bulb-fill: rgba(77, 107, 254, 0.18);",
        "  --dsh-launcher-bulb-stroke: #2B4BD8;",
        "  --dsh-launcher-filament-stroke: #2B4BD8;",
        "  --dsh-launcher-lit-fill: #4D6BFE;",
        "  --dsh-launcher-lit-stroke: #1B365D;",
        "  --dsh-launcher-lit-filament: #F2F5FF;",
        "  --dsh-launcher-lit-glow: rgba(77, 107, 254, 0.65);",
      );
    }
    if (isMcode) {
      // 浅粉 #ed94bd 在白底上对比度太低，与外壳 --experimental 的浅色档对齐；
      // 点亮后的灯泡 / 灯丝 / 光晕同样换成深一档的粉，不残留暖黄。
      lightPalette.push(
        "  --dsh-launcher-cord: #ad3b73;",
        "  --dsh-launcher-lit-fill: #e470a6;",
        "  --dsh-launcher-lit-stroke: #ad3b73;",
        "  --dsh-launcher-lit-filament: #7d2a55;",
        "  --dsh-launcher-lit-glow: rgba(228, 112, 166, 0.78);",
      );
    }
    rules.push(LIGHT_SELECTOR + " #" + ROOT_ID + " {");
    for (var i = 0; i < lightPalette.length; i++) {
      rules.push(lightPalette[i]);
    }
    rules.push("}");

    return rules.join("\n");
  }

  /**
   * 请外壳把其管理窗口提升到点击位置附近。
   * `point` 是点击的屏幕坐标（MouseEvent.screenX/Y，CSS 像素）；
   * 外壳会把面板移到该坐标附近，让用户无需在另一块显示器上寻找窗口。
   * 当 Tauri IPC 不可用或命令被拒绝时，`onError` 触发，调用方可以
   * 把暖色光替换为红色错误闪烁。
   *
   * 灯所在的三个表面（dsh / MiniMax 工作台 webview 与 official-chat strip
   * webview）都保留 `window.__TAURI__` 不动，因此直接读取是正确的：在注入与
   * 点击之间没有任何指纹脚本会阉割桥接通道。
   */
  function invokeFocusMainShell(point, onError) {
    try {
      var tauri = window.__TAURI__;
      if (tauri && tauri.core && typeof tauri.core.invoke === "function") {
        tauri.core
          .invoke("focus_main_shell", { x: Math.round(point.x), y: Math.round(point.y) })
          .catch(function (err) {
            console.warn("dsh-xlink: focus_main_shell failed:", err);
            onError();
          });
      } else {
        console.warn("dsh-xlink: __TAURI__ unavailable; focus_main_shell not sent");
        onError();
      }
    } catch (err) {
      console.warn("dsh-xlink: focus_main_shell failed:", err);
      onError();
    }
  }

  function inject() {
    if (document.getElementById(ROOT_ID)) {
      return;
    }

    // MiniMax 工作台的页面外壳由它自己的 React 树渲染，DOMContentLoaded 时
    // 可能还没挂上：灯要挂进 `[data-webui-shell]` 才能继承 rail 宽度变量，
    // 所以等它出现（不设上限：这个容器就是页面本身，出现后不再变）。
    var host = lampHost();
    if (!host) {
      setTimeout(inject, 100);
      return;
    }

    var style = document.getElementById(STYLE_ID);
    if (!style) {
      style = document.createElement("style");
      style.id = STYLE_ID;
      style.textContent = buildCss();
      document.head.appendChild(style);
    }

    var root = document.createElement("div");
    root.id = ROOT_ID;

    var btn = document.createElement("button");
    btn.type = "button";
    btn.className = "dsh-launcher-btn";
    btn.title = "显示主工作台";
    btn.setAttribute("aria-label", "显示主工作台");
    btn.innerHTML = SVG;
    root.appendChild(btn);

    // 点击切换灯的开/关（不会自动熄灭）。每次点击仍会调用 focus_main_shell
    // 把管理面板提到最前；若 IPC 失败，灯会回到关闭状态并显示红色错误
    // 提示，直到下一次点击。
    var isOn = false;
    btn.addEventListener("pointerdown", function () {
      btn.classList.add("dsh-launcher-pulled");
    });
    var release = function () {
      btn.classList.remove("dsh-launcher-pulled");
    };
    btn.addEventListener("pointerup", release);
    btn.addEventListener("pointerleave", release);
    btn.addEventListener("click", function (ev) {
      isOn = !isOn;
      btn.classList.remove("dsh-launcher-err");
      btn.classList.toggle("dsh-launcher-on", isOn);
      invokeFocusMainShell({ x: ev.screenX, y: ev.screenY }, function () {
        isOn = false;
        btn.classList.remove("dsh-launcher-on");
        btn.classList.add("dsh-launcher-err");
      });
    });

    host.appendChild(root);

    // 绳色 = 顶部光带在接触点上的渐变色（光带脚本暴露同一份渐变；官方对话
    // strip 没有光带，取不到就退回各表面自己的品牌色）。接触点横坐标 = 灯的
    // 左缘 + 按钮 6px 内边距 + svg 里绳的 x=12；渐变变化很缓，几像素误差看不出来。
    var tintCord = function () {
      var sampler = window.__DSH_TITLEBAR_PULSE_COLOR__;
      if (typeof sampler !== "function" || typeof root.getBoundingClientRect !== "function") {
        return;
      }
      var color = sampler(root.getBoundingClientRect().left + 18);
      if (color) {
        root.style.setProperty("--dsh-launcher-cord", color);
      }
    };
    tintCord();
    // shortcut: MiniMax 的 rail 收起 / 展开走 CSS 变量、不触发 resize，绳色要等
    // 下一次窗口 resize 才重算；真碍眼时再补 ResizeObserver。
    window.addEventListener("resize", tintCord);
  }

  function mountWhenPoppedOut() {
    var documentRoot = document.documentElement;
    if (documentRoot.hasAttribute(POPOUT_ATTR)) {
      inject();
      return;
    }
    var observer = new MutationObserver(function () {
      if (!documentRoot.hasAttribute(POPOUT_ATTR)) return;
      observer.disconnect();
      inject();
    });
    observer.observe(documentRoot, { attributes: true, attributeFilter: [POPOUT_ATTR] });
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", mountWhenPoppedOut, { once: true });
  } else {
    mountWhenPoppedOut();
  }
})();
