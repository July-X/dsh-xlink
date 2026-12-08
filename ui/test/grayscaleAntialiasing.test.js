import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

// 「灰度抗锯齿（实验）」的回归判据。
//
// 这个开关容易以「界面看着有、真机上没生效」的方式静默坏掉：
//   ① 灰度抗锯齿必须在任何 WebView2 环境创建之前写进进程环境。放到
//      `setup()` 或前端 localStorage 里，界面照常能点，WebView2 却已经建好，
//      重启后也不会变；
//   ② 它必须持久化到 Rust 设置里，面板「保存配置」不能顺手把它清掉；
//   ③ Windows 之外不显示、不设置该环境变量；
//
// 这里读源码而不是渲染组件：Rust 的启动顺序与 WebView2 环境创建时机在
// 静态层面就能钉死，真机像素证据另见本轮 A/B 实拍报告。

const read = (path) => readFileSync(path, 'utf8');

const panel = read('ui/src/shell/SettingsPanel.vue');
const settingsRs = read('src-tauri/src/shell/settings.rs');
const renderingRs = read('src-tauri/src/shell/webview_rendering.rs');
const shellModRs = read('src-tauri/src/shell/mod.rs');
const commandsRs = read('src-tauri/src/commands.rs');
const libRs = read('src-tauri/src/lib.rs');
const perfRs = read('src-tauri/src/diagnostics/perf.rs');
const acl = JSON.parse(read('src-tauri/permissions/app-commands.json'));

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

const tpl = templateOf(panel);
const script = scriptOf(panel);

test('设置页只在 Windows 显示灰度抗锯齿开关，并明确提示重启与作用范围', () => {
  const block = tpl.match(
    /<div\s+v-if="isWindowsPlatform"\s+class="windows-rendering-option">([\s\S]*?)<\/div>\s*<\/div>/g
  )?.find((item) => item.includes('GRAYSCALE_AA_LABEL'));
  assert.ok(block, '找不到灰度抗锯齿的 Windows 开关行');

  assert.match(block, /\{\{\s*GRAYSCALE_AA_LABEL\s*\}\}/);
  assert.match(block, /:model-value="grayscaleAntialiasing"/);
  assert.match(block, /@change="onToggleGrayscaleAntialiasing"/);
  assert.match(block, /:loading="isLoading\('grayscaleAntialiasing'\)"/);
  assert.match(block, /影响 dsh-xlink 进程内所有 WebView 的文字/);
  assert.match(block, /含工作台与官网网页版/, '作用范围要写全：工作台与官网网页版也在同一进程');
  assert.match(block, /OLED \/ 高 DPI 可试/);
  assert.match(block, /\{\{\s*GRAYSCALE_AA_RESTART_HINT\s*\}\}/);
  assert.doesNotMatch(block, /dev \/ release/, '面向用户的说明不介绍构建形态');
  assert.match(script, /const GRAYSCALE_AA_LABEL = '灰度抗锯齿（实验）'/);
  assert.match(
    script,
    /const GRAYSCALE_AA_RESTART_HINT = '重启 dsh-xlink 后生效。'/,
    '重启提示必须是明确的一句话，不能藏在 tooltip 里'
  );
  // 「只影响管理界面」是错的：环境变量作用于进程内所有 WebView2 环境。
  assert.doesNotMatch(block, /仅影响|只影响管理界面/);
});

test('开关写入 Rust 设置并在成功后提示重启，不静默重启', () => {
  assert.match(
    script,
    /invoke\('set_grayscale_antialiasing',\s*\{\s*enabled:\s*!!enabled\s*\}\)/,
    '开关必须调 Rust 命令持久化，不能只写 localStorage'
  );
  assert.match(script, /store\.view\.settings\.grayscale_antialiasing = applied/);
  assert.match(script, /toastSuccess\('已保存。' \+ GRAYSCALE_AA_RESTART_HINT\)/);
  assert.doesNotMatch(script, /app\.restart|location\.reload/, '不得静默重启应用');
});

test('Rust 设置默认关闭、显式值跨重启保留，且保存端口时不会被清掉', () => {
  assert.match(
    settingsRs,
    /pub grayscale_antialiasing: Option<bool>/,
    'Settings 必须持久化灰度抗锯齿偏好'
  );
  assert.match(settingsRs, /grayscale_antialiasing: None/, '默认值必须是 None（按关处理）');
  assert.match(
    settingsRs,
    /pub fn grayscale_antialiasing_enabled\(settings: &Settings\) -> bool \{\s*settings\.grayscale_antialiasing\.unwrap_or\(false\)/,
    '默认关闭的语义必须集中在一个函数里'
  );
  assert.match(
    commandsRs,
    /pub async fn set_grayscale_antialiasing\(enabled: bool\)/,
    '缺少写设置的命令'
  );
  assert.match(
    commandsRs,
    /settings::save_shared_grayscale_antialiasing\(enabled\)\?;/,
    '命令必须写入跨壳共享偏好（dev / release 共用 WebView2 档案）'
  );
  assert.match(settingsRs, /const SHARED_RENDERING_FILE: &str = "webview-rendering\.json";/);
  assert.match(settingsRs, /pub fn save_shared_grayscale_antialiasing\(enabled: bool\)/);
  assert.match(settingsRs, /fn migrate_shared_grayscale_antialiasing\(\)/);
  assert.match(
    perfRs,
    /settings::load_for_shell_checked\(settings::current_mode\(\)\)/,
    '状态轮询必须读生效设置，否则开关会被下一轮轮询回显成关闭'
  );
  assert.match(
    commandsRs,
    /grayscale_antialiasing: incoming\s*\.grayscale_antialiasing\s*\.or\(previous\.grayscale_antialiasing\)/,
    'panel 保存端口时必须继承灰度开关，不能把它悄悄关掉'
  );
  const local = acl.permission.find((item) => item.identifier === 'allow-local-commands');
  assert.ok(local, '缺少 allow-local-commands');
  assert.ok(
    local.commands.allow.includes('set_grayscale_antialiasing'),
    '新命令必须在 ACL 白名单里'
  );
  assert.match(libRs, /commands::set_grayscale_antialiasing,/, '新命令必须注册到 invoke handler');
});

test('启动期在创建任何 WebView2 之前设置环境变量，保留已有参数', () => {
  assert.match(
    renderingRs,
    /const BROWSER_ARGUMENTS_ENV: &str = "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS";/
  );
  assert.match(renderingRs, /const DISABLE_LCD_TEXT_ARG: &str = "--disable-lcd-text";/);
  assert.match(
    renderingRs,
    /#\[cfg\(target_os = "windows"\)\][\s\S]*use crate::shell::settings;/,
    'settings import 必须只在 Windows 编译，macOS clippy -D warnings 会抓 unused_imports'
  );
  assert.match(
    shellModRs,
    /#\[cfg\(target_os = "windows"\)\]\s*pub\(crate\) mod webview_rendering;/,
    '模块声明必须只在 Windows 编译'
  );
  assert.match(
    renderingRs,
    /#\[cfg\(target_os = "windows"\)\][\s\S]*std::env::set_var\(BROWSER_ARGUMENTS_ENV, merged\)/,
    '只有 Windows 才设置 WebView2 参数'
  );
  assert.match(
    renderingRs,
    /existing[\s\S]*\.split_whitespace\(\)[\s\S]*\.any\(\|arg\| arg == DISABLE_LCD_TEXT_ARG\)/,
    '已有参数里已经带灰度开关时不得重复追加'
  );
  assert.match(
    renderingRs,
    /format!\("\{trimmed\} \{DISABLE_LCD_TEXT_ARG\}"\)/,
    '追加时必须保留用户/测试已有的其他参数'
  );

  const applyAt = libRs.indexOf('shell::webview_rendering::apply_startup_environment()');
  const builderAt = libRs.indexOf('let builder = tauri::Builder::default()');
  assert.ok(applyAt >= 0, 'run() 没有调用启动期环境设置');
  assert.ok(builderAt >= 0, '找不到 Builder 创建点');
  assert.ok(
    applyAt < builderAt,
    '环境设置必须早于 Builder：配置窗口在 app.run() 里创建，晚一步 WebView2 环境就已经建好'
  );
  assert.match(
    libRs,
    /#\[cfg\(target_os = "windows"\)\]\s*shell::webview_rendering::apply_startup_environment\(\);/,
    '调用点也要只在 Windows 编译；其他平台没有这个模块'
  );
});
