import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import test from 'node:test';
import { runInNewContext } from 'node:vm';

test('theme comparison updates the split and accessible value', () => {
  const values = {};
  const range = {
    value: '50',
    setAttribute(name, value) { values[name] = value; },
    addEventListener(name, handler) { values[name] = handler; },
  };
  const compare = {
    querySelector: () => range,
    style: { setProperty(name, value) { values[name] = value; } },
  };
  const document = { querySelectorAll: (selector) => selector === ".compare" ? [compare] : [], querySelector: () => null };
  runInNewContext(readFileSync(new URL('./site.js', import.meta.url), 'utf8'), { document });
  assert.equal(values['--split'], '50%');
  for (const light of [0, 37, 100]) {
    range.value = String(light);
    values.input();
    assert.equal(values['--split'], `${light}%`);
    assert.equal(values['aria-valuetext'], `浅色界面 ${light}%，深色界面 ${100 - light}%`);
  }
});

const source = readFileSync(new URL('./site.js', import.meta.url), 'utf8');
const element = (extra = {}) => ({
  handlers: {}, attributes: {}, dataset: {},
  classList: { add() {}, remove() {} },
  addEventListener(name, handler) { this.handlers[name] = handler; },
  setAttribute(name, value) { this.attributes[name] = value; },
  ...extra,
});

test('screen theme updates image, accessible state and enlarged image together', () => {
  const image = element({ dataset: { light: 'light.webp', dark: 'dark.webp' } });
  const link = element();
  const buttons = ['light', 'dark'].map((screenTheme) => element({ dataset: { screenTheme } }));
  const screen = element({
    querySelector: (selector) => ({ '[data-screen-image]': image, '[data-screen-link]': link, '[data-screen-title]': { textContent: '插件管理' } })[selector],
    querySelectorAll: () => buttons,
  });
  const document = { querySelectorAll: (selector) => selector === '[data-screen]' ? [screen] : [], querySelector: () => null };
  runInNewContext(source, { document });
  for (const [index, theme, label] of [[1, 'dark', '深色'], [0, 'light', '浅色'], [1, 'dark', '深色']]) {
    buttons[index].handlers.click();
    assert.equal(image.src, `${theme}.webp`);
    assert.equal(link.href, image.src);
    assert.match(image.alt, new RegExp(label));
    assert.equal(link.dataset.caption, `插件管理 · ${label} · 示例数据`);
    assert.equal(buttons[index].attributes['aria-pressed'], 'true');
    assert.equal(buttons[1 - index].attributes['aria-pressed'], 'false');
  }
});

test('image viewer preserves modified links, closes and restores focus, and reopens', () => {
  const image = element();
  const caption = element();
  const original = element();
  const close = element();
  let focused = 0;
  const link = element({ href: 'plugins-dark.webp', dataset: { caption: '插件管理 · 深色 · 示例数据' }, focus() { focused++; } });
  const classes = new Set();
  const viewer = element({
    open: false,
    showModal() { this.open = true; },
    close() { this.open = false; this.handlers.close(); },
    querySelector: (selector) => ({ img: image, '#image-viewer-caption': caption, '[data-viewer-original]': original, '[data-viewer-close]': close })[selector],
  });
  const document = {
    querySelector: () => viewer,
    querySelectorAll: (selector) => selector === '[data-lightbox]' ? [link] : [],
    documentElement: { classList: { add: (v) => classes.add(v), remove: (v) => classes.delete(v) } },
  };
  runInNewContext(source, { document });
  link.handlers.click({ ctrlKey: true, preventDefault() { assert.fail('modified clicks must use native navigation'); } });
  assert.equal(viewer.open, false);
  let prevented = 0;
  const click = () => link.handlers.click({ button: 0, preventDefault() { prevented++; } });
  click();
  assert.equal(viewer.open, true);
  assert.equal(image.src, link.href);
  assert.equal(original.href, link.href);
  assert.equal(caption.textContent, link.dataset.caption);
  assert.ok(classes.has('viewer-open'));
  viewer.handlers.click({ target: image });
  assert.equal(viewer.open, true);
  close.handlers.click();
  assert.equal(viewer.open, false);
  assert.equal(focused, 1);
  assert.equal(classes.size, 0);
  click();
  viewer.handlers.click({ target: viewer });
  assert.equal(viewer.open, false);
  assert.equal(focused, 2);
  assert.equal(prevented, 2);
});

test('topbar wordmark uses the light vermilion brand color', () => {
  const css = readFileSync(new URL('./style.css', import.meta.url), 'utf8');
  assert.match(css, /\.brand strong\s*\{[^}]*color:\s*#a83e43/i, '顶栏英文主字标是朱砂红');
});

test('pages offer original-image fallbacks, labeled themes and dialog close controls', () => {
  for (const file of ['index.html', 'features.html']) {
    const html = readFileSync(new URL(file, import.meta.url), 'utf8');
    assert.match(html, /<script src="site.js" defer><\/script>/);
    assert.match(html, /<dialog[^>]+aria-labelledby="image-viewer-caption"/);
    assert.match(html, /data-viewer-close autofocus aria-label="关闭图片预览"/);
    for (const name of ['plugins', 'memory']) {
      assert.match(html, new RegExp(`href="assets/${name}-light.webp"`));
      assert.match(html, new RegExp(`data-dark="assets/${name}-dark.webp"`));
    }
    assert.match(html, /aria-pressed="true"/);
    assert.match(html, /示例数据/);
  }
});

test('unsupported dialog leaves ordinary image links untouched', () => {
  let intercepted = false;
  const document = {
    querySelector: () => ({}),
    querySelectorAll: (selector) => selector === '[data-lightbox]' ? [{ addEventListener() { intercepted = true; } }] : [],
  };
  runInNewContext(source, { document });
  assert.equal(intercepted, false);
});

test('home and features agree on the recommended MiniMax WebUI version', () => {
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  const features = readFileSync(new URL('./features.html', import.meta.url), 'utf8');
  assert.match(home, /<b>≥ 0\.1\.9<\/b><span>建议使用的 MiniMax WebUI 版本<\/span>/);
  assert.match(features, /建议使用 MiniMax WebUI ≥ 0\.1\.9/);
});

test('in-page and cross-page navigation targets exist', () => {
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  const features = readFileSync(new URL('./features.html', import.meta.url), 'utf8');
  const ids = (html) => new Set([...html.matchAll(/\sid="([^"]+)"/g)].map((match) => match[1]));
  const homeIds = ids(home);
  const featureIds = ids(features);
  for (const [, id] of home.matchAll(/href="features\.html#([^"]+)"/g)) assert.ok(featureIds.has(id), `features.html#${id}`);
  for (const [, id] of features.matchAll(/href="#([^"]+)"/g)) assert.ok(featureIds.has(id), `features.html#${id}`);
  for (const [, id] of home.matchAll(/href="#([^"]+)"/g)) assert.ok(homeIds.has(id), `index.html#${id}`);
});

test('every referenced local asset exists', () => {
  for (const file of ['index.html', 'features.html']) {
    const html = readFileSync(new URL(file, import.meta.url), 'utf8');
    const refs = [...html.matchAll(/(?:src|href|data-light|data-dark)="(assets\/[^"]+)"/g)].map((match) => match[1]);
    const candidates = [...html.matchAll(/srcset="([^"]+)"/g)]
      .flatMap((match) => match[1].split(',').map((part) => part.trim().split(' ')[0]));
    for (const ref of new Set([...refs, ...candidates])) {
      assert.ok(existsSync(new URL(ref, import.meta.url)), file + ' -> ' + ref);
    }
  }
});

test('download entries follow the current release version', () => {
  const { version } = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'));
  const dot = (text) => text.split('.').join('[.]');
  const tag = 'desktop-v' + dot(version);
  const asset = 'dsh-xlink_' + dot(version) + '_x64';
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  for (const name of [asset + '-setup[.]exe', asset + '[.]dmg', asset + '[.]app[.]tar[.]gz']) {
    assert.match(home, new RegExp('releases/download/' + tag + '/' + name));
  }
  assert.match(home, /releases[/]latest[/]download[/]latest[.]json/);
  assert.match(home, new RegExp('releases/tag/' + tag));
  assert.match(home, new RegExp('最新 v' + dot(version)));
});


// 发布事实：换版本时先在这里登记日期、体积与 SHA256，首页没同步就会红。
const RELEASE_FACTS = {
  '0.8.3-rc.2': {
    published: '2026-12-07',
    windowsBytes: 10864758,
    windowsSha256: '1f4c96e056f3ab6ccd18569d301909b30248ca26519f2bcf9621c5d3d9a6554b',
    dmgBytes: 14075156,
  },
};

test('首页写的发布事实与真实 Release 一致', () => {
  const { version } = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'));
  const facts = RELEASE_FACTS[version];
  assert.ok(facts, `发布 ${version} 前先在 site.test.mjs 的 RELEASE_FACTS 登记日期、体积与 SHA256`);
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  assert.ok(home.includes(facts.published), '首页没有写当前版本的发布日期');
  assert.ok(home.includes(facts.windowsSha256), '首页没有写当前版本的 Windows 安装包 SHA256');
  assert.ok(home.includes(`${(facts.windowsBytes / 1048576).toFixed(1)} MB`), '首页的 Windows 安装包体积与发布事实不一致');
  assert.ok(home.includes(`${(facts.dmgBytes / 1048576).toFixed(1)} MB`), '首页的 macOS 磁盘映像体积与发布事实不一致');
});

test('首页写明三步开始与下载校验', () => {
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  for (const title of ['下载对应平台的安装包', '安装并连接 DSH 内核', '打开会话，接着对话']) {
    assert.ok(home.includes(title), '首页缺少上手步骤：' + title);
  }
  assert.match(home, /<code class="download-sha">[0-9a-f]{64}<\/code>/);
  assert.match(home, /releases\/latest/);
});

test('README 记着首页的 slogan 正文', () => {
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  const readme = readFileSync(new URL('./README.md', import.meta.url), 'utf8');
  const slogan = home.match(/<p class="slogan-copy">([^<]+)<\/p>/);
  assert.ok(slogan, '首页找不到 slogan 正文');
  assert.ok(readme.includes(slogan[1].trim()), 'website/README.md 里的 slogan 正文与首页不一致');
});
