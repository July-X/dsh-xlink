import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { browser, expect } from '@wdio/globals';
import { inside } from '../launcher.mjs';
import { connect, parseLaunchUrl } from '../../scripts/side-chat-p0-probe.mjs';

const input = '#gemini-preset-role';
const enabled = '[role="switch"][aria-label="启用 Gemini · Antigravity 预设"]';
const memory = '[role="switch"][aria-label="Gemini 预设召回工作台记忆"]';
const goal = '[role="switch"][aria-label="Gemini 预设读取会话目标"]';
const workspace = '[role="switch"][aria-label="Gemini 预设读取工作区文件"]';
const search = '[role="switch"][aria-label="Gemini 预设搜索工作区文本"]';

async function openPresetGroups() {
  await browser.waitUntil(async () => await browser.execute((selector) => {
    for (const header of document.querySelectorAll('.gemini-preset .el-collapse-item__header')) {
      if (header.getAttribute('aria-expanded') !== 'true') header.click();
    }
    return !!document.querySelector(selector);
  }, input));
}

async function navigate(label) {
  await browser.execute((label) => {
    window.requestAnimationFrame = (callback) => window.setTimeout(() => callback(Date.now()), 16);
    window.cancelAnimationFrame = (id) => window.clearTimeout(id);
    [...document.querySelectorAll('.nav-item')]
      .find((item) => item.querySelector('.nav-item__label').textContent.trim() === label).click();
  }, label);
}

function waitRole(role) {
  return openPresetGroups().then(() => browser.waitUntil(async () =>
    (await browser.execute((selector) => document.querySelector(selector)?.value, input)) === role
  ));
}

function readSwitch(selector) {
  return browser.execute((selector) => document.querySelector(selector)?.getAttribute('aria-checked'), selector);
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

async function editAndSave(role, switches) {
  await openPresetGroups();
  await browser.execute((input, role, switches) => {
    const textarea = document.querySelector(input);
    textarea.value = role;
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
    for (const selector of switches) document.querySelector(selector).closest('.el-switch').click();
  }, input, role, switches);
  // 保存按钮只在 dirty 时出现；先等它真的出现再点。
  await browser.waitUntil(async () => await browser.execute(() =>
    [...document.querySelectorAll('.gemini-preset button')]
      .some((button) => button.getClientRects().length > 0 && button.textContent.trim() === '保存预设')
  ));
  await browser.execute(() => [...document.querySelectorAll('.gemini-preset button')]
    .find((button) => button.textContent.trim() === '保存预设').click());
}

function invoke(command, args = {}) {
  return browser.executeAsync((command, args, done) => {
    const core = window.__TAURI__.core;
    if (command === 'start_kernel') args.onEvent = new core.Channel();
    core.invoke(command, args).then(result => done({ result }), error => done({ failure: String(error) }));
  }, command, args);
}

async function ipc(command, args) {
  const response = await invoke(command, args);
  assert.equal(response.failure, undefined);
  return response.result;
}

describe('Gemini 预设设置', function () {
  it('默认关闭；关闭确认取消不写盘，重新开启恢复保存配置', async () => {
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
    expect(await browser.execute((selector) => !!document.querySelector(selector), input)).toBe(false);

    await togglePreset();
    await waitPresetSwitch(true);
    await waitRole('恢复角色');
    expect(await readSwitch(search)).toBe('true');
    expect(JSON.parse(readFileSync(preferences, 'utf8')).enabled).toBe(true);

    await togglePreset();
    await answerConfirm('取消');
    expect(await readSwitch(enabled)).toBe('true');
    expect(JSON.parse(readFileSync(preferences, 'utf8')).enabled).toBe(true);

    await togglePreset();
    await answerConfirm('关闭 Gemini');
    await waitPresetSwitch(false);
    expect(await browser.execute((selector) => !!document.querySelector(selector), input)).toBe(false);
    const disabled = JSON.parse(readFileSync(preferences, 'utf8'));
    expect(disabled.enabled).toBe(false);
    expect(disabled.role).toBe('恢复角色');
    expect(readFileSync(patch, 'utf8')).toBe('[]\n');

    await togglePreset();
    await waitPresetSwitch(true);
    await waitRole('恢复角色');
    expect(await readSwitch(search)).toBe('true');
  });

  it('读取旧角色与记忆偏好，经真实 IPC 保存并重新载入默认值', async () => {
    // Before this test the repository launcher has verified the runtime's data root.
    const profile = join(process.env.DSH_E2E_EXPECTED_HOME, 'kernels', 'dsh', 'instances', 'default-dev', 'home', 'profiles', 'web');
    mkdirSync(profile, { recursive: true });
    const legacy = '- insert:\n    - id: xlink-antigravity-native\n      name: legacy.js\n      config: {role: "旧角色", recallMemory: true}\n';
    const patch = join(profile, 'cordis.patch.yml');
    const preferences = join(profile, 'xlink-gemini-preset.json');
    writeFileSync(patch, legacy);
    rmSync(preferences, { force: true });

    await navigate('概览');
    await navigate('设置');
    await waitRole('旧角色');
    expect(await readSwitch(enabled)).toBe('true');
    expect(await readSwitch(memory)).toBe('true');
    expect(await readSwitch(goal)).toBe('false');
    expect(await readSwitch(workspace)).toBe('false');
    expect(await readSwitch(search)).toBe('false');
    await editAndSave('  新角色  ', [memory, goal, workspace, search]);
    await waitRole('新角色');
    expect(JSON.parse(readFileSync(preferences, 'utf8'))).toEqual({
      role: '新角色', recallMemory: false, goalTool: true, workspaceRead: true, workspaceSearch: true, enabled: true,
    });
    expect(readFileSync(patch, 'utf8')).toBe(legacy);

    await navigate('概览');
    await browser.waitUntil(async () =>
      !(await browser.execute((selector) => !!document.querySelector(selector), input))
    );
    await navigate('设置');
    await waitRole('新角色');
    expect(await readSwitch(memory)).toBe('false');
    expect(await readSwitch(goal)).toBe('true');
    expect(await readSwitch(workspace)).toBe('true');
    expect(await readSwitch(search)).toBe('true');
    await editAndSave(' ', [goal, workspace, search]);
    await waitRole('');
    expect(JSON.parse(readFileSync(preferences, 'utf8'))).toEqual({
      role: '', recallMemory: false, goalTool: false, workspaceRead: false, workspaceSearch: false, enabled: true,
    });
  });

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
      assert.equal(fallback.role, '保留角色');
      assert.equal(fallback.goalTool, true);
      assert.match(fallback.warning, /xlink-gemini-preset\.json/);
      assert.equal(readFileSync(preferences, 'utf8'), '{broken');
      assert.equal(fallback.recoverable, true);
      await navigate('概览');
      await browser.waitUntil(async () => !(await browser.execute((selector) => !!document.querySelector(selector), input)));
      await navigate('设置');
      await waitRole('保留角色');
      await browser.execute(() => [...document.querySelectorAll('.gemini-preset button')]
        .find(button => button.textContent.trim() === '保留损坏原件并保存').click());
      await browser.waitUntil(async () => (await ipc('acp_get_preset')).recoverable !== true);
      const backups = readdirSync(profile).filter(file => file.startsWith('xlink-gemini-preset.json.corrupt-'));
      assert.equal(backups.length, 1);
      assert.equal(readFileSync(join(profile, backups[0]), 'utf8'), '{broken');
      assert.equal(JSON.parse(readFileSync(preferences, 'utf8')).goalTool, true);
      await ipc('stop_kernel');
      writeFileSync(preferences, '{"role":"启动角色"}');
      await start();
      await awaitApplied();
      const before = await ipc('acp_get_preset');
      assert.equal(before.role, '启动角色');
      assert.equal(before.recallMemory, false);
      assert.equal(before.goalTool, true);
      const saved = await ipc('acp_save_preset', {
        preferences: { role: '重启角色', recallMemory: true, goalTool: true, workspaceRead: true, workspaceSearch: true },
      });
      assert.equal(saved.applyState, 'pendingRestart');
      await navigate('概览');
      await browser.waitUntil(async () => !(await browser.execute((selector) => !!document.querySelector(selector), input)));
      await navigate('设置');
      await waitRole('重启角色');
      await browser.waitUntil(async () => await browser.execute(() =>
        [...document.querySelectorAll('.gemini-preset__status')].some((node) => node.textContent.includes('重启'))
      ));
      await ipc('stop_kernel');
      await start();
      await awaitApplied();
      const after = await ipc('acp_get_preset');
      assert.equal(after.role, '重启角色');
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
      const rejected = await invoke('acp_save_preset', { preferences: { role: '应拒绝保存' } });
      assert.match(rejected.failure, /cordis\.patch\.yml/u);
      await start();
      assert.equal(readFileSync(patch, 'utf8'), duplicate);
    } finally {
      await ipc('stop_kernel').catch(() => {});
    }
  });
});
