import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { browser, expect } from '@wdio/globals';

const input = '#gemini-preset-role';
const memory = '[role="switch"][aria-label="Gemini 预设召回工作台记忆"]';
const goal = '[role="switch"][aria-label="Gemini 预设读取会话目标"]';
const workspace = '[role="switch"][aria-label="Gemini 预设读取工作区文件"]';

async function navigate(label) {
  await browser.execute((label) => {
    window.requestAnimationFrame = (callback) => window.setTimeout(() => callback(Date.now()), 16);
    window.cancelAnimationFrame = (id) => window.clearTimeout(id);
    [...document.querySelectorAll('.nav-item')]
      .find((item) => item.querySelector('.nav-item__label').textContent.trim() === label).click();
  }, label);
}

function waitRole(role) {
  return browser.waitUntil(async () =>
    (await browser.execute((selector) => document.querySelector(selector)?.value, input)) === role
  );
}

function readSwitch(selector) {
  return browser.execute((selector) => document.querySelector(selector)?.getAttribute('aria-checked'), selector);
}

async function editAndSave(role, switches) {
  await browser.execute((input, role, switches) => {
    const textarea = document.querySelector(input);
    textarea.value = role;
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
    for (const selector of switches) document.querySelector(selector).closest('.el-switch').click();
  }, input, role, switches);
  await browser.execute(() => [...document.querySelectorAll('.gemini-preset button')]
    .find((button) => button.textContent.trim() === '保存预设').click());
}

describe('Gemini 预设设置', function () {
  it('读取旧角色与记忆偏好，经真实 IPC 保存并重新载入默认值', async () => {
    // Before this test the repository launcher has verified the runtime's data root.
    const profile = join(process.env.DSH_E2E_EXPECTED_HOME, 'kernels', 'dsh', 'instances', 'default-dev', 'home', 'profiles', 'web');
    mkdirSync(profile, { recursive: true });
    const legacy = '- insert:\n    - id: xlink-antigravity-native\n      name: legacy.js\n      config: {role: "旧角色", recallMemory: true}\n';
    const patch = join(profile, 'cordis.patch.yml');
    const preferences = join(profile, 'xlink-gemini-preset.json');
    writeFileSync(patch, legacy);

    await navigate('设置');
    await waitRole('旧角色');
    expect(await readSwitch(memory)).toBe('true');
    expect(await readSwitch(goal)).toBe('false');
    expect(await readSwitch(workspace)).toBe('false');
    await editAndSave('  新角色  ', [memory, goal, workspace]);
    await waitRole('新角色');
    expect(JSON.parse(readFileSync(preferences, 'utf8'))).toEqual({
      role: '新角色', recallMemory: false, goalTool: true, workspaceRead: true,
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
    await editAndSave(' ', [goal, workspace]);
    await waitRole('');
    expect(JSON.parse(readFileSync(preferences, 'utf8'))).toEqual({ role: '', recallMemory: false });
  });
});
