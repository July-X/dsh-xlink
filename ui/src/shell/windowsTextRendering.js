import { ref } from 'vue';
import { emit, listen } from './bridge.js';

const STORAGE_KEY = 'dsh-xlink:windows-text-rendering';
const CHANGE_EVENT = 'ui-windows-text-rendering-changed';
export const windowsTextRendering = ref(false);
let windows = false;

function readPreference() {
  try {
    return window.localStorage?.getItem(STORAGE_KEY) === '1';
  } catch {
    return false;
  }
}

export function initWindowsTextRendering(isWindows, viewer = false) {
  windows = isWindows;
  windowsTextRendering.value = windows && readPreference();
  if (!windows) return;
  if (!viewer) return;

  applyWindowsTextRendering(true);
  // As with theme, independent WebViews may not receive a DOM storage event.
  let receivedUpdate = false;
  void listen(CHANGE_EVENT, ({ payload } = {}) => {
    if (typeof payload !== 'boolean') return;
    receivedUpdate = true;
    windowsTextRendering.value = payload;
    applyWindowsTextRendering(true);
  }).then(() => {
    // Catch up if the setting changed while the viewer was subscribing.
    if (receivedUpdate) return;
    windowsTextRendering.value = readPreference();
    applyWindowsTextRendering(true);
  }).catch(() => {});
}

export function applyWindowsTextRendering(ownedSurface) {
  document.documentElement.toggleAttribute(
    'data-windows-text-rendering',
    windows && ownedSurface && windowsTextRendering.value,
  );
}

export function setWindowsTextRendering(next) {
  if (!windows || typeof next !== 'boolean' || next === windowsTextRendering.value) return;
  windowsTextRendering.value = next;
  try {
    window.localStorage?.setItem(STORAGE_KEY, next ? '1' : '0');
  } catch {
    // 宿主禁用存储时，本次运行的开关仍然有效。
  }
  void emit(CHANGE_EVENT, next).catch(() => {});
}
