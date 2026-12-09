// 真实 WebView 布局检查（2026-11-01 OPT-10）。
//
// 静态 CSS 检查器只能回答「层叠后写了什么」，回答不了「元素实际在哪、有没有
// 被裁掉、按钮可不可点」。这里用真实壳的 computedStyle / getBoundingClientRect
// 看默认窗口（1366×768）下的代表性页面：概览主面板、记忆编辑弹窗。
//
// 失败必须带元素、期望值与实际值；不做整页像素快照，避免维护一大片会漂的图。

import { browser, expect } from '@wdio/globals';

const runAsync = (body) =>
  browser.executeAsync(
    'var done = arguments[arguments.length - 1]; (async () => {' +
      body +
      '})().then(done, (e) => done({ __error: String(e) }));'
  );

function failWith(label, expected, actual) {
  throw new Error(label + '：期望 ' + JSON.stringify(expected) + '，实际 ' + JSON.stringify(actual));
}

describe('真实 WebView 布局', function () {
  before(async () => {
    await browser.waitUntil(
      async () =>
        (await browser.execute(
          () => typeof window.__TAURI__ !== 'undefined' && typeof window.document !== 'undefined'
        )) === true,
      { timeout: 30_000, timeoutMsg: '等待壳页面加载超时' }
    );
    await browser.execute(() => {
      window.requestAnimationFrame = (callback) => window.setTimeout(() => callback(Date.now()), 16);
      window.cancelAnimationFrame = (id) => window.clearTimeout(id);
    });
  });

  async function clickNav(label) {
    const clicked = await runAsync(
      'const items = [...document.querySelectorAll(".nav-item")];' +
        'const target = items.find((el) => el.textContent.trim().startsWith(' + JSON.stringify(label) + '));' +
        'if (!target) return { labels: items.map((el) => el.textContent.trim()) };' +
        'target.click();' +
        'return { clicked: target.textContent.trim() };'
    );
    expect(clicked?.__error).toBeUndefined();
    expect(clicked?.clicked).toBe(label);
  }

  async function waitTitle(title) {
    await browser.waitUntil(
      async () =>
        (await runAsync("return document.querySelector('h1.page-title')?.textContent.trim();")) ===
        title,
      { timeout: 30_000, timeoutMsg: '页面标题没有挂载：' + title }
    );
  }

  it('概览主面板在 1366×768 内没有横向溢出，关键动作可达', async () => {
    await clickNav('概览');
    await waitTitle('概览');
    await browser.waitUntil(
      async () =>
        (await runAsync('return !!document.querySelector(".overview-grid");')) === true,
      { timeout: 30_000, timeoutMsg: '概览主栅格没有挂载' }
    );
    // 面板切换是 Transition out-in：栅格先出现时卡片子树还在下一拍挂载，
    // 直接量会拿到 null（2026-11-01 E2E 实测）。等卡片真的在 DOM 里再量。
    await browser.waitUntil(
      async () =>
        (await runAsync('return document.querySelectorAll(".overview-grid .card").length > 0;')) ===
        true,
      { timeout: 30_000, timeoutMsg: '概览卡片没有挂载' }
    );

    const measure = await runAsync(
      'const main = document.querySelector("main");' +
        'const card = document.querySelector(".overview-grid .card");' +
        'const actions = document.querySelector(".overview-grid .kernel-header-actions");' +
        'const rect = (el) => {' +
        ' if (!el) return null;' +
        ' const r = el.getBoundingClientRect();' +
        ' return { x: r.x, y: r.y, width: r.width, height: r.height, top: r.top, right: r.right, bottom: r.bottom, left: r.left };' +
        '};' +
        'actions?.scrollIntoView({ block: "center" });' +
        'const a = rect(actions);' +
        'return {' +
        ' viewport: { w: window.innerWidth, h: window.innerHeight },' +
        ' main: { scrollWidth: main.scrollWidth, clientWidth: main.clientWidth },' +
        ' cardsNow: document.querySelectorAll(".overview-grid .card").length,' +
        ' gridsNow: document.querySelectorAll(".overview-grid").length,' +
        ' titleNow: document.querySelector("h1.page-title")?.textContent,' +
        ' card: rect(card),' +
        ' actions: a,' +
        ' actionsVisible: !!a && a.width > 0 && a.height > 0 && a.right <= window.innerWidth + 1 && a.bottom <= window.innerHeight + 1' +
        '};'
    );
    expect(measure?.__error).toBeUndefined();
    expect(measure.viewport.w).toBeGreaterThanOrEqual(1000);
    // 主区域横向溢出 = 右侧内容被固定窗口裁掉，用户既看不到也点不到。
    if (measure.main.scrollWidth > measure.main.clientWidth + 1) {
      failWith('main 横向溢出', { scrollWidth: measure.main.clientWidth }, measure.main);
    }
    if (!measure.card) failWith('概览卡片缺失', '存在 .overview-grid .card', null);
    if (measure.card.right > measure.viewport.w + 1) {
      failWith('卡片右缘超出窗口', measure.viewport.w, measure.card);
    }
    if (!measure.actionsVisible) {
      failWith('内核动作按钮不可达', '按钮完整落在视口内', measure.actions);
    }
  });

  it('浅色 / 深色主题都应用 token，且切换不改变卡片宽度', async () => {
    const result = await runAsync(
      'const html = document.documentElement;' +
        'const wasDark = html.classList.contains("dark");' +
        'const card = document.querySelector(".overview-grid .card");' +
        'const beforeWidth = card?.getBoundingClientRect().width || 0;' +
        'html.classList.remove("dark");' +
        'const lightColor = getComputedStyle(card).color;' +
        'const lightBg = getComputedStyle(card).backgroundColor;' +
        'html.classList.add("dark");' +
        'const darkColor = getComputedStyle(card).color;' +
        'const darkBg = getComputedStyle(card).backgroundColor;' +
        'const darkWidth = card?.getBoundingClientRect().width || 0;' +
        'html.classList.toggle("dark", wasDark);' +
        'return { lightColor, lightBg, darkColor, darkBg, beforeWidth, darkWidth };'
    );
    expect(result?.__error).toBeUndefined();
    if (!(result.lightColor !== result.darkColor || result.lightBg !== result.darkBg)) {
      failWith('深浅主题的卡片颜色没有变化', '至少一项 token 生效', result);
    }
    if (Math.abs(result.beforeWidth - result.darkWidth) > 1) {
      failWith('切换主题改变了卡片宽度', result.beforeWidth, result.darkWidth);
    }
  });

  it('记忆编辑弹窗的页脚按钮在视口内可点，长文本不横向溢出', async () => {
    await clickNav('记忆');
    await waitTitle('记忆');
    await browser.waitUntil(
      async () => (await runAsync(
        'const button = [...document.querySelectorAll("button")].find((el) => el.textContent.trim() === "新建记忆");' +
          'if (!button || button.disabled) return false;' +
          'button.click();' +
          'return true;'
      )) === true,
      { timeout: 30_000, timeoutMsg: '新建记忆按钮没有进入可用状态' }
    );
    await browser.waitUntil(
      async () => (await runAsync('return !!document.querySelector(".memory-dialog");')) === true,
      { timeout: 30_000, timeoutMsg: '记忆编辑弹窗没有挂载' }
    );
    // 真的填满上限附近的长中文标题与长正文（含无空格长串），否则这条只测了空表单。
    const longTitle = ('长文本布局验证标题'.repeat(10)).slice(0, 80);
    const longBody = ('这是一段用于验证记忆弹窗长中文正文换行与滚动的文本，不应该把弹窗横向撑出视口。'.repeat(12)) +
      'https://example.com/' + 'a'.repeat(180);
    const titleInput = await browser.$('.memory-dialog input[placeholder^="一句话标题"]');
    await titleInput.setValue(longTitle);
    const bodyInput = await browser.$('.memory-dialog textarea[placeholder^="写清约定"]');
    await bodyInput.setValue(longBody);
    await browser.waitUntil(
      async () => (await titleInput.getValue()).length === longTitle.length,
      { timeout: 10_000, timeoutMsg: '长标题没有写进弹窗' }
    );
    const dialog = await runAsync(
      'const el = document.querySelector(".memory-dialog");' +
        'const main = document.querySelector("main");' +
        'const footer = el.querySelector(".el-dialog__footer");' +
        'el.scrollIntoView({ block: "nearest" });' +
        'const rect = footer.getBoundingClientRect();' +
        'const buttons = [...footer.querySelectorAll("button")].map((b) => {' +
        ' const r = b.getBoundingClientRect();' +
        ' return { text: b.textContent.trim(), right: r.right, bottom: r.bottom, width: r.width };' +
        '});' +
        'return { dialogRight: el.getBoundingClientRect().right, mainOverflow: main.scrollWidth > main.clientWidth + 1, main: { scrollWidth: main.scrollWidth, clientWidth: main.clientWidth }, footer: { right: rect.right, bottom: rect.bottom }, buttons, viewport: { w: window.innerWidth, h: window.innerHeight } };'
    );
    expect(dialog?.__error).toBeUndefined();
    if (dialog.dialogRight > dialog.viewport.w + 1) {
      failWith('弹窗右缘超出窗口', dialog.viewport.w, dialog.dialogRight);
    }
    if (dialog.mainOverflow) {
      failWith('长文本把主区域横向撑开', { scrollWidth: dialog.main.clientWidth }, dialog.main);
    }
    if (dialog.buttons.length < 2) failWith('弹窗页脚按钮不足', 2, dialog.buttons);
    for (const button of dialog.buttons) {
      if (button.right > dialog.viewport.w + 1 || button.bottom > dialog.viewport.h + 1 || button.width <= 0) {
        failWith('弹窗页脚按钮不可达：' + button.text, '完整落在视口内', button);
      }
    }
    // 清空草稿再取消，避免弹「放弃这条记忆？」挡住后续用例。
    await titleInput.setValue('');
    await bodyInput.setValue('');
    // 关闭弹窗，避免影响后续用例。
    await runAsync(
      'const button = [...document.querySelectorAll(".el-dialog__footer button")].find((el) => el.textContent.trim() === "取消");' +
        'button?.click();' +
        'return { closed: !!button };'
    );
  });

  it('OpenAI Key 管理弹窗在窄窗中固定尺寸并折叠长掩码', async () => {
    // 折叠圆点后仍留一段超长的连续字符，单独验证浏览器能换行。
    const prefix = 'e2e-mask-' + 'W'.repeat(120);
    const suffix = 'E2E9';
    const original = await browser.getWindowRect();
    const frameWidth = original.width - await browser.execute(() => window.innerWidth);
    try {
      await browser.setWindowRect(null, null, 512 + frameWidth, original.height);
      await browser.waitUntil(async () => {
        const width = await browser.execute(() => window.innerWidth);
        return Math.abs(width - 512) <= 16;
      }, { timeout: 5_000, timeoutMsg: 'WebView 没有缩到约 512 CSS px' });

      await browser.execute((masked) => {
        // Tauri 的 invoke 不可改写。只替换状态请求的协议响应，其余 IPC 原样通过。
        const fetch = window.fetch;
        const endpoint = window.__TAURI__.core.convertFileSrc('openai_keys_rpc', 'ipc');
        window.__restoreOpenaiKeysFetch = () => { window.fetch = fetch; };
        window.fetch = (url, options) => {
          if (url === endpoint && JSON.parse(options.body).method === 'state') {
            return Promise.resolve(new Response(JSON.stringify({
              accounts: [],
              keys: [],
              targetRef: 'OPENAI_API_KEY',
              target: { ref: 'OPENAI_API_KEY', configured: true, writable: true, source: 'env', masked },
            }), {
              headers: { 'Content-Type': 'application/json', 'Tauri-Response': 'ok' },
            }));
          }
          return fetch.call(window, url, options);
        };
      }, prefix + '•'.repeat(240) + suffix);

      const opened = await runAsync("await window.__TAURI__.core.invoke('open_openai_keys_manager'); return true;");
      if (opened !== true) failWith('原生入口未能打开 OpenAI Key 管理', true, opened);
      await browser.waitUntil(async () => browser.execute((start, end) => {
        const text = document.querySelector('.ok-dialog .ok-code')?.textContent.trim();
        return !!text && text.startsWith(start) && text.endsWith(end);
      }, prefix, suffix), { timeout: 15_000, timeoutMsg: '弹窗没有显示合成的外部凭据掩码' });

      const layout = await browser.execute(() => {
        const dialog = document.querySelector('.ok-dialog');
        const body = dialog.querySelector('.el-dialog__body');
        const text = body.querySelector('.ok-code').textContent.trim();
        const content = body.firstElementChild;
        const size = () => [dialog.offsetWidth, dialog.offsetHeight];
        content.style.display = 'none';
        const emptySize = size();
        const emptyBodyWidth = body.clientWidth;
        content.style.removeProperty('display');
        const spacer = document.createElement('div');
        spacer.style.height = '200vh';
        body.appendChild(spacer);
        const filledSize = size();
        const filledBodyWidth = body.clientWidth;
        body.scrollTop = body.scrollHeight;
        const internalScroll = body.scrollTop > 0;
        spacer.remove();
        body.scrollTop = 0;
        return {
          text, emptySize, filledSize, emptyBodyWidth, filledBodyWidth, internalScroll,
          scrollWidth: body.scrollWidth,
          clientWidth: body.clientWidth,
        };
      });
      const expectedMask = prefix + '…' + suffix;
      if (layout.text !== expectedMask) {
        failWith('外部凭据掩码没有折叠', expectedMask, layout.text);
      }
      if (layout.clientWidth <= 0 || layout.scrollWidth > layout.clientWidth + 1) {
        failWith('OpenAI Key 管理弹窗内容横向溢出', '0 < clientWidth 且 scrollWidth ≤ clientWidth + 1', layout);
      }
      expect(layout.filledSize).toEqual(layout.emptySize);
      expect(layout.filledBodyWidth).toBe(layout.emptyBodyWidth);
      expect(layout.internalScroll).toBe(true);
    } finally {
      try {
        await browser.execute(() => {
          window.__restoreOpenaiKeysFetch?.();
          delete window.__restoreOpenaiKeysFetch;
          document.querySelector('.ok-dialog .el-dialog__headerbtn')?.click();
        });
      } finally {
        await browser.setWindowRect(original.x, original.y, original.width, original.height);
      }
    }
  });

  it('布局检测器能抓到故意注入的横向溢出（反向验证）', async () => {
    const detected = await runAsync(
      'const main = document.querySelector("main");' +
        'const probe = document.createElement("div");' +
        'probe.id = "layout-probe";' +
        'probe.style.width = "3000px";' +
        'probe.style.height = "20px";' +
        'main.appendChild(probe);' +
        'const overflow = main.scrollWidth > main.clientWidth + 1;' +
        'probe.remove();' +
        'return { overflow, scrollWidth: main.scrollWidth, clientWidth: main.clientWidth };'
    );
    expect(detected?.__error).toBeUndefined();
    if (!detected.overflow) {
      failWith('检测器没有发现注入的横向溢出', 'overflow=true', detected);
    }
  });
});
