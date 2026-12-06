// 覆盖范围（2026-12-05 阶段 1 收尾）：
// - 壳设置页仍有页面级 E2E：启用开关、关闭确认的取消 / 确认、诊断卡、工作台入口提示，
//   以及损坏预设的恢复入口。
// - 工作台「设置 → 模型」页尾的 Gemini · Antigravity 卡片没有页面级 E2E：open_harness
//   之后内嵌 WebDriver 的窗口表会变空（No window could be found），无法稳定切到 harness
//   操作插件卡片（见 docs/operations/development.md 与 docs/features/side-chat/acceptance-2026-12-01.md）。
//   卡片逻辑由 plugins/antigravity-native/test/client.test.mjs 覆盖，真实 UI 留给人工验收。
// - 需要 DSH_E2E_GEMINI_KERNEL 的隔离用例继续覆盖后端保存、重启生效与损坏恢复。
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { browser, expect } from '@wdio/globals';
import { inside } from '../launcher.mjs';
import { connect, parseLaunchUrl } from '../../scripts/side-chat-p0-probe.mjs';

const enabled = '[role="switch"][aria-label="启用 Gemini · Antigravity 预设"]';
const diagnostics = '.gemini-diag';
const hint = '.gemini-preset__hint';

async function navigate(label) {
  await browser.execute((label) => {
    window.requestAnimationFrame = (callback) => window.setTimeout(() => callback(Date.now()), 16);
    window.cancelAnimationFrame = (id) => window.clearTimeout(id);
    [...document.querySelectorAll('.nav-item')]
      .find((item) => item.querySelector('.nav-item__label').textContent.trim() === label).click();
  }, label);
}

function readEnabled() {
  return browser.execute((selector) => document.querySelector(selector)?.getAttribute('aria-checked'), enabled);
}

async function waitPresetSwitch(value) {
  await browser.waitUntil(async () => await browser.execute((selector, value) => {
    const element = document.querySelector(selector);
    return element?.getAttribute('aria-checked') === String(value);
  }, enabled, value));
}

async function togglePreset() {
  await browser.execute((selector) => document.querySelector(selector).closest('.el-switch').click(), enabled);
}

async function answerConfirm(label) {
  await browser.waitUntil(async () => await browser.execute((label) => {
    const button = [...document.querySelectorAll('.el-message-box__btns button')]
      .find((element) => element.getClientRects().length > 0 && element.textContent.trim() === label);
    if (!button) return false;
    button.click();
    return true;
  }, label));
  await browser.waitUntil(async () => await browser.execute(() =>
    ![...document.querySelectorAll('.el-message-box')].some((element) => element.getClientRects().length > 0)
  ));
}

/** 壳设置只留开关、诊断卡与入口提示；角色 / 工具表单已迁到工作台卡片。 */
async function expectShellOnlyPresetForm() {
  const shell = await browser.execute((hintSelector) => ({
    roleInput: !!document.querySelector('#gemini-preset-role'),
    collapse: !!document.querySelector('.gemini-preset .el-collapse'),
    removedButtons: [...document.querySelectorAll('.gemini-preset button')]
      .map((button) => button.textContent.trim())
      .filter((label) => label === '保存预设'),
    hint: document.querySelector(hintSelector)?.textContent ?? '',
  }), hint);
  expect(shell.roleInput).toBe(false);
  expect(shell.collapse).toBe(false);
  expect(shell.removedButtons).toEqual([]);
  expect(shell.hint).toContain('角色跟随 DSH 当前预设');
}

async function waitDiagnostics() {
  await browser.waitUntil(async () => await browser.execute((selector) => {
    const node = document.querySelector(selector);
    if (!node) return false;
    return node.querySelectorAll('.gemini-diag__row').length === 5
      && !node.textContent.includes('正在检测…');
  }, diagnostics));
}

function invoke(command, args = {}) {
  return browser.executeAsync((command, args, done) => {
    const core = window.__TAURI__.core;
    if (command === 'start_kernel') args.onEvent = new core.Channel();
    core.invoke(command, args).then(result => done({ result }), error => done({ failure: String(error) }));
  }, command, args);
}

async function ipc(command, args = {}) {
  const response = await invoke(command, args);
  assert.equal(response.failure, undefined);
  return response.result;
}

describe('Gemini 预设设置', function () {
  it('默认关闭；关闭确认取消不写盘，重新开启保留保存配置', async () => {
    const profile = join(process.env.DSH_E2E_EXPECTED_HOME, 'kernels', 'dsh', 'instances', 'default-dev', 'home', 'profiles', 'web');
    mkdirSync(profile, { recursive: true });
    const patch = join(profile, 'cordis.patch.yml');
    const preferences = join(profile, 'xlink-gemini-preset.json');
    writeFileSync(patch, '[]\n');
    writeFileSync(preferences, JSON.stringify({
      enabled: false,
      role: '恢复角色',
      recallMemory: false,
      goalTool: false,
      workspaceRead: false,
      workspaceSearch: true,
    }));

    await navigate('概览');
    await navigate('设置');
    await waitPresetSwitch(false);
    await expectShellOnlyPresetForm();
    expect(await browser.execute((selector) => !!document.querySelector(selector), diagnostics)).toBe(false);

    await togglePreset();
    await waitPresetSwitch(true);
    await waitDiagnostics();
    await expectShellOnlyPresetForm();
    expect(JSON.parse(readFileSync(preferences, 'utf8')).enabled).toBe(true);

    await togglePreset();
    await answerConfirm('取消');
    expect(await readEnabled()).toBe('true');
    expect(JSON.parse(readFileSync(preferences, 'utf8')).enabled).toBe(true);

    await togglePreset();
    await answerConfirm('关闭 Gemini');
    await waitPresetSwitch(false);
    await expectShellOnlyPresetForm();
    const disabled = JSON.parse(readFileSync(preferences, 'utf8'));
    expect(disabled.enabled).toBe(false);
    expect(disabled.role).toBe('恢复角色');
    expect(readFileSync(patch, 'utf8')).toBe('[]\n');

    await togglePreset();
    await waitPresetSwitch(true);
    expect((await ipc('acp_get_preset')).legacyRole).toBe('恢复角色');
    await expectShellOnlyPresetForm();
  });

  it('旧偏好经真实 IPC 保存并回读，壳只显示诊断卡', async () => {
    // Before this test the repository launcher has verified the runtime's data root.
    const profile = join(process.env.DSH_E2E_EXPECTED_HOME, 'kernels', 'dsh', 'instances', 'default-dev', 'home', 'profiles', 'web');
    mkdirSync(profile, { recursive: true });
    const legacy = '- insert:\n    - id: xlink-antigravity-native\n      name: legacy.js\n      config: {role: "旧角色", recallMemory: true}\n';
    const patch = join(profile, 'cordis.patch.yml');
    const preferences = join(profile, 'xlink-gemini-preset.json');
    writeFileSync(patch, legacy);
    rmSync(preferences, { force: true });

    const before = await ipc('acp_get_preset');
    expect(before.legacyRole).toBe('旧角色');
    expect(before.role).toBeUndefined();
    expect(before.recallMemory).toBe(true);
    expect(before.enabled).toBe(true);
    // 记忆与只读工具固定开启：旧接线里缺省 / false 的项也读成 true。
    expect(before.goalTool).toBe(true);
    expect(before.workspaceRead).toBe(true);
    expect(before.workspaceSearch).toBe(true);

    await navigate('概览');
    await navigate('设置');
    await waitPresetSwitch(true);
    await waitDiagnostics();
    await expectShellOnlyPresetForm();

    const saved = await ipc('acp_save_preset', {
      preferences: { recallMemory: false, goalTool: false, workspaceRead: false, workspaceSearch: false },
    });
    expect(saved.legacyRole).toBe('旧角色');
    expect(JSON.parse(readFileSync(preferences, 'utf8'))).toEqual({
      role: '旧角色', recallMemory: true, goalTool: true, workspaceRead: true, workspaceSearch: true, enabled: true,
    });
    expect(readFileSync(patch, 'utf8')).toBe(legacy);

    const reloaded = await ipc('acp_get_preset');
    expect(reloaded.legacyRole).toBe('旧角色');
    expect(reloaded.recallMemory).toBe(true);
    expect(reloaded.goalTool).toBe(true);
    expect(reloaded.workspaceRead).toBe(true);
    expect(reloaded.workspaceSearch).toBe(true);

    // 旧角色不会静默覆盖；只有显式停用才移除该键并记录一次性标记。
    const retired = await ipc('acp_save_preset', {
      preferences: { recallMemory: false, goalTool: false, workspaceRead: false, workspaceSearch: false },
      retireLegacyRole: true,
    });
    expect(retired.legacyRole).toBeUndefined();
    const retiredFile = JSON.parse(readFileSync(preferences, 'utf8'));
    expect(retiredFile.role).toBeUndefined();
    expect(retiredFile.legacyRoleRetired).toBe(true);
  });

  it('损坏预设且没有旧接线时，壳设置可保留原件并直接启用', async () => {
    const profile = join(process.env.DSH_E2E_EXPECTED_HOME, 'kernels', 'dsh', 'instances', 'default-dev', 'home', 'profiles', 'web');
    mkdirSync(profile, { recursive: true });
    const patch = join(profile, 'cordis.patch.yml');
    const preferences = join(profile, 'xlink-gemini-preset.json');
    writeFileSync(patch, '[]\n');
    writeFileSync(preferences, '{broken');

    await navigate('概览');
    await navigate('设置');
    await waitPresetSwitch(false);
    await browser.waitUntil(async () => await browser.execute((hintSelector) => {
      const warning = document.querySelector('.gemini-preset__status');
      return !!warning && warning.textContent.includes('xlink-gemini-preset.json')
        && document.querySelector(hintSelector)?.textContent.includes('角色跟随 DSH 当前预设');
    }, hint));
    expect(await browser.execute(() => [...document.querySelectorAll('.gemini-preset button')]
      .some((button) => button.textContent.trim() === '保留损坏原件并保存'))).toBe(true);

    // 直接拨开关：启用动作必须先恢复损坏文件，不能被 load() 失败挡住。
    await togglePreset();
    await waitPresetSwitch(true);
    expect(JSON.parse(readFileSync(preferences, 'utf8')).enabled).toBe(true);
    const backups = readdirSync(profile).filter(file => file.startsWith('xlink-gemini-preset.json.corrupt-'));
    expect(backups.length).toBe(1);
    expect(readFileSync(join(profile, backups[0]), 'utf8')).toBe('{broken');
    expect(readFileSync(patch, 'utf8')).toBe('[]\n');
  });

  // 旧用例在壳设置页操作角色、记忆与工具开关并点「保存预设」；这些元素已移除。
  // WebDriver 目前无法寻址 harness（见文件头），先显式跳过，等驱动能稳定切到工作台后补：
  // 输入角色、断言四项固定开启状态、点保存，并断言 .xlink-antigravity-status 应用状态。
  it.skip('工作台「设置 → 模型」页尾卡片：角色、固定开关、保存与应用状态（待补）', function () {});

  const isolatedKernel = process.env.DSH_E2E_GEMINI_KERNEL;
  (isolatedKernel ? it : it.skip)('隔离 DSH 继续启动并确认重启后实际生效的预设', async function () {
    this.timeout(320_000);
    await browser.setTimeout({ script: 120_000 });
    const runRoot = process.env.DSH_E2E_RUN_ROOT;
    const fixture = realpathSync(isolatedKernel);
    assert.ok(inside(dirname(dirname(runRoot)), fixture), 'DSH 测试副本须位于隔离任务目录');
    const version = JSON.parse(readFileSync(join(fixture, 'node_modules/@deepseek-ai/dsh/package.json'), 'utf8')).version;
    assert.match(version, /^\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?$/);
    const home = process.env.DSH_E2E_EXPECTED_HOME;
    const install = join(home, 'kernels', 'dsh', 'versions', version);
    mkdirSync(dirname(install), { recursive: true });
    if (!existsSync(install)) symlinkSync(fixture, install, process.platform === 'win32' ? 'junction' : 'dir');
    assert.equal(realpathSync(install), fixture);
    const disk = await ipc('disk_usage');
    const dataDir = dirname(disk.report.unreadable.find(path => path.endsWith('kernels')));
    writeFileSync(join(dataDir, 'active.txt'), version + '\n');
    const profile = join(home, 'kernels/dsh/instances/default-dev/home/profiles/web');
    const preferences = join(profile, 'xlink-gemini-preset.json');
    const patch = join(profile, 'cordis.patch.yml');
    mkdirSync(profile, { recursive: true });
    const awaitApplied = () => browser.waitUntil(async () => (await ipc('acp_get_preset')).applyState === 'applied');
    const start = async () => assert.equal((await ipc('start_kernel')).running, true);
    try {
      const header = '# Your patch layer for this dsh profile.\n';
      writeFileSync(patch, header + '--- [ ] # empty profile\n');
      writeFileSync(preferences, '{"enabled":true}');
      await start();
      await awaitApplied();
      const wired = readFileSync(patch, 'utf8');
      assert.ok(wired.startsWith(header + '--- # empty profile\n'));
      const preset = 'xlink-antigravity-native';
      assert.equal(wired.split(`    - id: ${preset}\n`).length - 1, 1);
      const logs = join(home, 'shell', 'dev', 'logs');
      let api;
      await browser.waitUntil(async () => {
        const filename = readdirSync(logs).filter(file => file.includes('default-dev-kernel-')).sort().at(-1);
        if (!filename) return false;
        const lines = readFileSync(join(logs, filename), 'utf8').split('\n').reverse().join('\n');
        const url = parseLaunchUrl(lines);
        if (!url) return false;
        try {
          api = await connect(url, () => lines);
          return true;
        } catch {
          return false;
        }
      }, { timeout: 30_000, timeoutMsg: '等待隔离 DSH 工作台启动地址' });
      const declaration = await api.call('agentPresets/read', { agentPreset: preset });
      assert.ok(declaration.content);
      const project = join(runRoot, 'gemini-bootstrap-project');
      mkdirSync(project);
      const { workspace: { workspaceId } } = await api.call('workspace/create', { request: { path: project } });
      const { sessionId } = await api.call('session/create', { request: { workspaceId, agentPreset: preset } });
      assert.ok(sessionId);
      console.log('空列表冷启动：真实 DSH RPC 可读 Gemini 预设并新建会话');
      await ipc('stop_kernel');
      writeFileSync(patch, '- insert:\n    - id: xlink-antigravity-native\n      name: legacy.js\n      config: {role: 保留角色, goalTool: true}\n');
      writeFileSync(preferences, '{broken');
      await start();
      await awaitApplied();
      const fallback = await ipc('acp_get_preset');
      assert.equal(fallback.legacyRole, '保留角色');
      assert.equal(fallback.goalTool, true);
      assert.match(fallback.warning, /xlink-gemini-preset\.json/);
      assert.equal(readFileSync(preferences, 'utf8'), '{broken');
      assert.equal(fallback.recoverable, true);
      const recovered = await ipc('acp_save_preset', {
        preferences: {
          recallMemory: fallback.recallMemory, goalTool: fallback.goalTool,
          workspaceRead: fallback.workspaceRead, workspaceSearch: fallback.workspaceSearch,
        },
        recover: true,
      });
      assert.notEqual(recovered.recoverable, true);
      assert.match(recovered.warning, /损坏的原预设已保留/);
      assert.equal(recovered.legacyRole, '保留角色');
      const backups = readdirSync(profile).filter(file => file.startsWith('xlink-gemini-preset.json.corrupt-'));
      assert.equal(backups.length, 1);
      assert.equal(readFileSync(join(profile, backups[0]), 'utf8'), '{broken');
      assert.equal(JSON.parse(readFileSync(preferences, 'utf8')).goalTool, true);
      await ipc('stop_kernel');
      writeFileSync(preferences, '{"role":"启动角色"}');
      await start();
      await awaitApplied();
      const before = await ipc('acp_get_preset');
      assert.equal(before.legacyRole, '启动角色');
      assert.equal(before.role, undefined);
      assert.equal(before.recallMemory, true);
      assert.equal(before.goalTool, true);
      const saved = await ipc('acp_save_preset', {
        preferences: { recallMemory: true, goalTool: true, workspaceRead: true, workspaceSearch: true },
      });
      assert.equal(saved.legacyRole, '启动角色');
      // 保存固定工具不改角色真值；应用状态只由固定工具摘要决定。
      const pending = await ipc('acp_get_preset');
      assert.equal(pending.applyState, 'applied');
      assert.equal(pending.legacyRole, '启动角色');
      await ipc('stop_kernel');
      await start();
      await awaitApplied();
      const after = await ipc('acp_get_preset');
      assert.equal(after.legacyRole, '启动角色');
      assert.equal(after.recallMemory, true);
      assert.equal(after.goalTool, true);
      assert.equal(after.workspaceRead, true);
      assert.equal(after.workspaceSearch, true);
      await ipc('stop_kernel');
      const valid = readFileSync(patch, 'utf8');
      const existing = valid.match(/- insert:\r?\n    - id: xlink-antigravity-native\r?\n      name: [^\n]+\n/);
      assert.ok(existing);
      const duplicate = valid + '\n' + existing[0];
      writeFileSync(patch, duplicate);
      const rejected = await invoke('acp_save_preset', { preferences: { recallMemory: true, goalTool: true, workspaceRead: true, workspaceSearch: true } });
      assert.match(rejected.failure, /cordis\.patch\.yml/u);
      await start();
      assert.equal(readFileSync(patch, 'utf8'), duplicate);
    } finally {
      await ipc('stop_kernel').catch(() => {});
    }
  });
});
