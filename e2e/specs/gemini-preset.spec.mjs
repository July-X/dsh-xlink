import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { browser, expect } from '@wdio/globals';

const input = '#gemini-preset-role';
const memory = '[role="switch"][aria-label="Gemini 预设召回工作台记忆"]';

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

function readMemory() {
  return browser.execute((selector) => document.querySelector(selector)?.getAttribute('aria-checked'), memory);
}

async function editAndSave(role, toggleMemory = false) {
  await browser.execute((input, memory, role, toggleMemory) => {
    const textarea = document.querySelector(input);
    textarea.value = role;
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
    if (toggleMemory) document.querySelector(memory).closest('.el-switch').click();
  }, input, memory, role, toggleMemory);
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
    expect(await readMemory()).toBe('true');
    await editAndSave('  新角色  ', true);
    await waitRole('新角色');
    expect(JSON.parse(readFileSync(preferences, 'utf8'))).toEqual({ role: '新角色', recallMemory: false });
    expect(readFileSync(patch, 'utf8')).toBe(legacy);

    await navigate('概览');
    await browser.waitUntil(async () =>
      !(await browser.execute((selector) => !!document.querySelector(selector), input))
    );
    await navigate('设置');
    await waitRole('新角色');
    expect(await readMemory()).toBe('false');
    await editAndSave(' ');
    await waitRole('');
    expect(JSON.parse(readFileSync(preferences, 'utf8'))).toEqual({ role: '', recallMemory: false });
  });
});
