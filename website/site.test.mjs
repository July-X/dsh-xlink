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
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  assert.match(home, /\.brand strong\s*\{[^}]*color:\s*#a83e43/i, '首页内联样式里的字标也是朱砂红');
});

test('功能页保留原图回退、主题切换与灯箱关闭', () => {
  const html = readFileSync(new URL('./features.html', import.meta.url), 'utf8');
  assert.match(html, /<script src="site.js" defer><\/script>/);
  assert.match(html, /<dialog[^>]+aria-labelledby="image-viewer-caption"/);
  assert.match(html, /data-viewer-close autofocus aria-label="关闭图片预览"/);
  for (const name of ['plugins', 'memory']) {
    assert.match(html, new RegExp(`href="assets/${name}-light.webp"`));
    assert.match(html, new RegExp(`data-dark="assets/${name}-dark.webp"`));
  }
  assert.match(html, /aria-pressed="true"/);
  assert.match(html, /示例数据/);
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

test('首页首屏是真实截图，带替代文本并标出示例数据', () => {
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  for (const name of ['overview-dark', 'overview-light']) {
    const tag = home.match(new RegExp(`<img[^>]*src="assets/${name}\\.webp"[^>]*>`));
    assert.ok(tag, '首页缺少 ' + name + '.webp');
    assert.match(tag[0], /alt="[^"]{10,}"/, name + ' 缺少替代文本');
  }
  assert.match(home, /示例数据/);
});

test('功能页写的 MiniMax WebUI 版本与界面图来源一致', () => {
  const features = readFileSync(new URL('./features.html', import.meta.url), 'utf8');
  const mock = readFileSync(new URL('../scripts/website-preview/index.html', import.meta.url), 'utf8');
  const version = mock.match(/package_version:\s*'([^']+)'/)?.[1];
  assert.ok(version, '界面图脚本里找不到 MiniMax WebUI 版本');
  assert.ok(features.includes(`MiniMax WebUI ≥ ${version}`), '功能页与界面图脚本的 MiniMax WebUI 版本对不上');
});

test('in-page and cross-page navigation targets exist', () => {
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  const features = readFileSync(new URL('./features.html', import.meta.url), 'utf8');
  const ids = (html) => new Set([...html.matchAll(/\sid="([^"]+)"/g)].map((match) => match[1]));
  const homeIds = ids(home);
  const featureIds = ids(features);
  for (const [, id] of home.matchAll(/href="features\.html#([^"]+)"/g)) assert.ok(featureIds.has(id), `features.html#${id}`);
  for (const [, id] of features.matchAll(/href="#([^"]+)"/g)) assert.ok(featureIds.has(id), `features.html#${id}`);
  for (const [, id] of features.matchAll(/href="index\.html#([^"]+)"/g)) assert.ok(homeIds.has(id), `index.html#${id}`);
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

// 发布事实：每次发稳定版时在这里登记安装包体积，首页没跟上就会红。
const RELEASE_FACTS = {
  '0.8.5': {
    windowsBytes: 11552108,
    dmgBytes: 15040379,
  },
};
const SITE_VERSION = Object.keys(RELEASE_FACTS)
  .filter((version) => !version.includes('-'))
  .sort((a, b) => a.localeCompare(b, 'en', { numeric: true }))
  .at(-1);

test('download entries follow the latest stable release', () => {
  assert.ok(SITE_VERSION && !SITE_VERSION.includes('-'), '首页下载必须指向稳定版');
  const dot = (text) => text.split('.').join('[.]');
  const tag = 'desktop-v' + dot(SITE_VERSION);
  const asset = 'dsh-xlink_' + dot(SITE_VERSION) + '_x64';
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  for (const name of [asset + '-setup[.]exe', asset + '[.]dmg']) {
    assert.match(home, new RegExp('releases/download/' + tag + '/' + name));
  }
  assert.match(home, /releases[/]latest/);
  assert.ok(home.includes('v' + SITE_VERSION), '首页没有写当前稳定版版本号');
  assert.ok(home.includes('Apple Silicon 原生构建暂时关闭'), '下载区没写 Apple Silicon 构建状态');
  assert.ok(!home.includes('Apple Silicon 原生构建从下一版起提供'), '下载区仍写着 Apple Silicon 从下一版提供');
});

test('首页首屏写出定位与三个差异点', () => {
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  assert.ok(home.includes('版本管理器与插件急救箱'), '首屏缺少定位');
  for (const text of ['内核多版本', '插件急救', '用量账本']) {
    assert.ok(home.includes(text), '首屏缺少差异点：' + text);
  }
});

test('首页写的安装包体积与真实 Release 一致', () => {
  const facts = RELEASE_FACTS[SITE_VERSION];
  assert.ok(facts, '发布稳定版前先在 site.test.mjs 的 RELEASE_FACTS 登记安装包体积');
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  assert.ok(home.includes(`${(facts.windowsBytes / 1048576).toFixed(1)} MB`), '首页的 Windows 安装包体积与发布事实不一致');
  assert.ok(home.includes(`${(facts.dmgBytes / 1048576).toFixed(1)} MB`), '首页的 macOS 磁盘映像体积与发布事实不一致');
});
test('首页下载区只有两个平台入口和一行体积', () => {
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  const assets = [...home.matchAll(/href="[^"]*releases\/download\/[^"]+"/g)];
  assert.equal(assets.length, 2, '当前稳定版首页应只有 Windows 与 Intel macOS 两个安装包入口');
  assert.equal((home.match(/href="[^"]*releases\/latest[^"]*"/g) || []).length, 1, '首页应只有一个全部 Release 资产入口');
  assert.equal((home.match(/安装包：Windows [\d.]+ MB · macOS [\d.]+ MB/g) || []).length, 1, '首页体积应只写一行');
});

test('README 记着首页的主标题', () => {
  const home = readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  const readme = readFileSync(new URL('./README.md', import.meta.url), 'utf8');
  const heading = home.match(/<h1>([\s\S]*?)<\/h1>/);
  assert.ok(heading, '首页找不到主标题');
  const title = heading[1].replace(/<[^>]+>/g, '').replace(/\s+/g, '');
  assert.ok(readme.replace(/\s+/g, '').includes(title), 'website/README.md 里记的主标题与首页不一致');
});
