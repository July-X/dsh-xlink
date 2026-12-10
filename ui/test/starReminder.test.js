import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { computed, effectScope, nextTick, ref, watch } from 'vue';

import {
  dismissStarReminder,
  reminderDayKey,
  setStarReminderEnabled,
  showStarReminderIfDue,
  STAR_REMINDER_SHOWN_KEY,
  STAR_REMINDER_URL,
  starReminderOn,
  starReminderVisible,
} from '../src/shell/starReminder.js';

// Star 提醒的“每天一次”与更新通道的接线都容易以“界面看着有、实际没生效”的方式
// 静默坏掉：提醒若只按按钮点击展示，重启后当天会再弹；通道若没接到 updater，
// 下拉照常能选，后台仍走配置里的默认 endpoint。这里先测纯逻辑，再扫源码接线。

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');
const panel = read('../src/shell/SettingsPanel.vue');
const app = read('../src/App.vue');
const reminder = read('../src/shell/StarReminder.vue');
const storeJs = read('../src/store.js');
const updaterRs = read('../../src-tauri/src/pkg/updater.rs');
const settingsRs = read('../../src-tauri/src/shell/settings.rs');
const commandsRs = read('../../src-tauri/src/commands.rs');
const libRs = read('../../src-tauri/src/lib.rs');
const acl = JSON.parse(read('../../src-tauri/permissions/app-commands.json'));
const pkg = JSON.parse(read('../../package.json'));
const tauriConf = JSON.parse(read('../../src-tauri/tauri.conf.json'));

function templateOf(src) {
  const start = src.indexOf('<template>');
  assert.ok(start >= 0, '找不到 <template>');
  const styleAt = src.indexOf('<style', start);
  return src.slice(start, styleAt > start ? styleAt : src.length).replace(/<!--[\s\S]*?-->/g, '');
}

function scriptOf(src) {
  const start = src.indexOf('<script');
  assert.ok(start >= 0, '找不到 <script');
  return src
    .slice(start, src.indexOf('</script>', start))
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/^\s*\/\/.*$/gm, '');
}

function fakeStorage() {
  const values = new Map();
  return {
    getItem: (key) => (values.has(key) ? values.get(key) : null),
    setItem: (key, value) => values.set(key, String(value)),
  };
}

function resetReminder() {
  starReminderOn.value = false;
  starReminderVisible.value = false;
}

test('未保存过时 Star 提醒默认开启', () => {
  assert.equal(starReminderOn.value, true, '首次启动就该提醒');
});

test('Star 提醒只在开关打开、窗口可见时每天展示一次', () => {
  resetReminder();
  const storage = fakeStorage();
  const morning = new Date(2026, 11, 8, 9, 0);
  assert.equal(reminderDayKey(morning), '2026-12-08', '日期键必须按本地日历日');

  assert.equal(showStarReminderIfDue({ storage, now: morning, hidden: false }), false, '开关关着时不提醒');

  starReminderOn.value = true;
  assert.equal(showStarReminderIfDue({ storage, now: morning, hidden: true }), false, '窗口隐藏时不提醒');
  assert.equal(starReminderVisible.value, false);
  assert.equal(showStarReminderIfDue({ storage, now: morning, hidden: false }), true, '窗口可见后才提醒');
  dismissStarReminder();
  assert.equal(showStarReminderIfDue({ storage, now: morning, hidden: false }), false, '同一天不重复提醒');
  assert.equal(
    showStarReminderIfDue({ storage, now: new Date(2026, 11, 9, 9, 0), hidden: false }),
    true,
    '第二天可以再次提醒'
  );
});

test('关闭 Star 提醒会立即收起卡片并停止后续提醒', () => {
  resetReminder();
  const storage = fakeStorage();
  starReminderOn.value = true;
  showStarReminderIfDue({ storage, now: new Date(2026, 11, 8, 9, 0), hidden: false });
  assert.equal(starReminderVisible.value, true);

  setStarReminderEnabled(false, storage);
  assert.equal(starReminderOn.value, false);
  assert.equal(starReminderVisible.value, false);
  assert.equal(
    showStarReminderIfDue({ storage, now: new Date(2026, 11, 9, 9, 0), hidden: false }),
    false,
    '关掉后第二天也不再提醒'
  );
});

test('保留嵌入会话跨日恢复时不计次，弹出后补提醒', async () => {
  resetReminder();
  const storage = fakeStorage();
  const yesterday = new Date(2026, 11, 8, 9);
  const today = new Date(2026, 11, 9, 9);
  starReminderOn.value = true;
  showStarReminderIfDue({ storage, now: yesterday, hidden: false });
  dismissStarReminder();
  const start = app.indexOf('const hasEmbeddedSession');
  const visibility = app.indexOf('function onVisibilityChange()');
  const run = new Function(
    'computed', 'watch', 'store', 'activeSession', 'activeSessionPoppedOut', 'starReminderOn',
    'document', 'pollStatus', 'refreshActivePanelData', 'showStarReminderIfDue',
    app.slice(start, app.indexOf('// 体验入口关着时', visibility)) + '\nreturn onVisibilityChange;'
  );
  const scope = effectScope();
  const poppedOut = ref(false);
  try {
    const restore = scope.run(() => run(
      computed, watch, { activePanel: 'sessions' }, ref({ kind: 'harness' }), poppedOut, starReminderOn,
      { hidden: false }, () => {}, () => {}, () => showStarReminderIfDue({ storage, now: today, hidden: false })
    ));
    restore();
    assert.equal(starReminderVisible.value, false);
    assert.equal(storage.getItem(STAR_REMINDER_SHOWN_KEY), reminderDayKey(yesterday));
    poppedOut.value = true;
    await nextTick();
    assert.equal(starReminderVisible.value, true);
    assert.equal(storage.getItem(STAR_REMINDER_SHOWN_KEY), reminderDayKey(today));
  } finally {
    scope.stop();
  }
});

test('设置页有更新通道与 Star 提醒两行，并即时保存', () => {
  const tpl = templateOf(panel);
  const script = scriptOf(panel);
  assert.match(tpl, /更新通道/);
  assert.match(tpl, /<el-option label="稳定版" value="stable" \/>/);
  assert.match(tpl, /<el-option label="测试版" value="test" \/>/);
  assert.match(tpl, /:model-value="updateChannel"/);
  assert.match(tpl, /@change="onUpdateChannelChange"/);
  assert.match(tpl, /<el-switch[\s\S]*?:model-value="starReminderOn"[\s\S]*?@change="setStarReminderEnabled"/);
  assert.match(script, /await setUpdateChannel\(value\)/);
  assert.match(script, /currentUpdateChannel/, '未保存时回显生效的更新通道');
  assert.match(storeJs, /store\.view\?\.settings\?\.update_channel \|\| 'test'/, '默认测试版：稳定清单在第一次正式版发布前不存在');
  assert.match(storeJs, /invoke\('set_update_channel', \{ channel \}\)/);
  assert.match(templateOf(panel), /启动或回到窗口前台时提醒/, 'Star 提醒的触发点要和实现一致');
});

test('主壳启动与回到前台时触发提醒，右下角卡片由系统浏览器打开 GitHub', () => {
  const tpl = templateOf(app);
  assert.match(tpl, /<StarReminder v-if="!hasEmbeddedSession" \/>/);
  assert.match(scriptOf(app), /showShellUpdateBanner\(e\.payload\.available, e\.payload\.channel\)/);
  assert.match(scriptOf(app), /onMounted\(\(\) => \{\s*maybeShowStarReminder\(\)/);
  assert.match(
    scriptOf(app),
    /function onVisibilityChange\(\) \{\s*if \(!document\.hidden\) \{[\s\S]*?maybeShowStarReminder\(\)/
  );
  assert.match(scriptOf(reminder), /openExternalLink\(STAR_REMINDER_URL, 'GitHub 仓库'\)/);
  assert.match(templateOf(reminder), /不再提醒/, '卡片要能永久关掉，而不是只有当天关闭');
  assert.match(scriptOf(reminder), /setStarReminderEnabled\(false\)/);
  assert.equal(
    STAR_REMINDER_URL,
    pkg.repository.url.replace(/\.git$/, ''),
    'Star 提醒必须指向 package.json 里的同一个仓库'
  );
});

test('更新通道持久化到设置，并由 updater 的检查与安装共同读取', () => {
  assert.match(settingsRs, /pub enum UpdateChannel \{\s*Stable,\s*Test,/);
  assert.match(settingsRs, /pub update_channel: Option<UpdateChannel>/);
  assert.match(settingsRs, /fn update_channel\(settings: &Settings\) -> UpdateChannel/);
  assert.match(settingsRs, /settings\.update_channel\.unwrap_or\(UpdateChannel::Test\)/);

  assert.match(commandsRs, /pub async fn set_update_channel\(/);
  assert.match(commandsRs, /update_channel: incoming\.update_channel\.or\(previous\.update_channel\)/);

  const local = acl.permission.find((item) => item.identifier === 'allow-local-commands');
  assert.ok(local, '缺少 allow-local-commands');
  assert.ok(local.commands.allow.includes('set_update_channel'), '新命令必须在 ACL 白名单里');
  assert.match(libRs, /commands::set_update_channel,/, '新命令必须注册到 invoke handler');

  const checkBody = updaterRs.slice(updaterRs.indexOf('pub async fn check('), updaterRs.indexOf('pub fn spawn_background_check'));
  const installBody = updaterRs.slice(updaterRs.indexOf('pub async fn install('), updaterRs.indexOf('pub fn confirm_shell_ready'));
  for (const [name, body] of [['check', checkBody], ['install', installBody]]) {
    assert.match(
      body,
      /settings::update_channel\(&settings::load_for_shell\(settings::current_mode\(\)\)\)/,
      name + ' 必须读取用户选择的更新通道'
    );
    assert.match(body, /channel_manifest\(channel\)/, name + ' 必须按通道选择清单');
  }
  assert.match(updaterRs, /\.endpoints\(vec!\[endpoint\.clone\(\)\]\)/, '解析出的清单必须覆盖 updater 的默认 endpoint');
  assert.match(updaterRs, /pub channel: UpdateChannel/, '检查结果必须带通道');
  assert.match(updaterRs, /app\.emit\(UPDATE_AVAILABLE_EVENT, info\)/, '后台事件必须带完整结果');
  assert.match(storeJs, /info\.channel !== currentUpdateChannel\(\)/, '旧通道的结果不能亮横幅');
  assert.match(storeJs, /showShellUpdateBanner\(info\.available, info\.channel\)/);
  assert.match(storeJs, /channel !== currentUpdateChannel\(\)/, '横幅本身也要校验通道');
  assert.match(updaterRs, /releases\/download\/desktop-stable\/latest\.json/, '稳定版必须有固定清单');
  assert.match(
    tauriConf.plugins.updater.endpoints[0],
    /^https:\/\/github\.com\/July-X\/dsh-xlink\/releases\/latest\/download\/latest\.json$/,
    '测试通道沿用 tauri.conf.json 的 releases/latest endpoint'
  );
  assert.match(updaterRs, /^\s*"https:\/\/github\.com\/July-X\/dsh-xlink\/releases\/download\/desktop-stable\/latest\.json";/m, '稳定通道与配置指向同一个仓库');
  assert.match(updaterRs, /UpdateChannel::Test => None/, '测试版必须沿用配置里的最新发布 endpoint');
});
