// 启动编排回归：真实 UI 的「启动工作台」只走 start_kernel；此前
// `startWorkbench({ enablePlugin })` / `restart_instance(deferStart)` 是已无
// 生产调用方的死分支（唯一调用方 openaiKeys 已删除），这里用 mock invoke 钉住
// 真正会执行的启动行为，同时防止旧重启死路径被悄悄接回去。
//
// 后端显式重启 `restart_instance` 的复探 / 慢启动保留 / 参数语义由 Rust 侧
// `src-tauri/src/commands.rs` 的 restart_flow_tests（restart_instance_with）
// 与 `src-tauri/src/kernel/lifecycle.rs` 的 restart 单测覆盖。
import assert from 'node:assert/strict';
import test from 'node:test';
import { startReport, statusView } from './lib/ipc-fixtures.mjs';

const calls = [];
let failStart = false;

globalThis.window = {
  __TAURI__: {
    core: {
      invoke(command, args) {
        calls.push({ command, args });
        if (command === 'start_kernel') {
          if (failStart) return Promise.reject(new Error('start failed'));
          return Promise.resolve(
            startReport({ port: 3090, running: true, safe_mode: false, incident: null })
          );
        }
        if (command === 'get_status') {
          return Promise.resolve(statusView({ kernel: { running: true } }));
        }
        if (command === 'list_instances') {
          return Promise.resolve([{ is_default: true, record: { id: 'default-dev' } }]);
        }
        if (command === 'restart_instance') {
          return Promise.resolve({ instance_id: 'default-dev', started: false, warning: null });
        }
        if (command === 'plugin_status') return Promise.resolve({ plugins: [] });
        if (command === 'skill_status') return Promise.resolve({ skills: [] });
        return Promise.resolve(undefined);
      },
      Channel: class {
        constructor() {
          this.onmessage = null;
        }
      },
    },
  },
  navigator: { userAgent: 'node' },
  addEventListener() {},
  removeEventListener() {},
  getComputedStyle() {
    return {
      transitionDuration: '0s',
      animationDuration: '0s',
      transitionDelay: '0s',
      animationDelay: '0s',
      getPropertyValue() {
        return '';
      },
    };
  },
};
Object.defineProperty(globalThis, 'navigator', {
  configurable: true,
  value: { userAgent: 'node' },
});
const makeElement = () => ({
  ownerDocument: globalThis.document,
  style: {},
  classList: { add() {}, remove() {}, contains() { return false; }, toggle() {} },
  addEventListener() {},
  removeEventListener() {},
  setAttribute() {},
  removeAttribute() {},
  appendChild() {},
  removeChild() {},
  insertBefore() {},
});
const body = makeElement();
globalThis.document = {
  hidden: false,
  createElement: makeElement,
  createElementNS: makeElement,
  createTextNode: makeElement,
  createComment: makeElement,
  body,
  documentElement: makeElement(),
  addEventListener() {},
  removeEventListener() {},
};
globalThis.requestAnimationFrame = (callback) => {
  callback();
  return 1;
};
globalThis.cancelAnimationFrame = () => {};

const { startWorkbench, store } = await import('../src/store.js');

function reset() {
  calls.length = 0;
  failStart = false;
  store.starting = false;
  store.view = null;
}

test('startWorkbench 真正执行的启动路径只调用 start_kernel 并传入进度通道', async () => {
  reset();
  const started = await startWorkbench({ openWindow: false });
  assert.equal(started, true, '启动成功应返回 true');
  const startCall = calls.find((call) => call.command === 'start_kernel');
  assert.ok(startCall, '必须调用 start_kernel');
  assert.ok(startCall.args && startCall.args.onEvent, '应传入进度通道');
  assert.equal(
    typeof startCall.args.onEvent.onmessage,
    'function',
    '进度通道应挂上 onmessage 回调'
  );
  assert.ok(
    calls.some((call) => call.command === 'resolve_harness_url'),
    'openWindow=false 时应解析工作台 URL 而不打开窗口'
  );
  assert.ok(
    !calls.some((call) => call.command === 'harness_open_loading' || call.command === 'open_harness'),
    'openWindow=false 不应打开工作台窗口'
  );
  assert.ok(
    !calls.some((call) =>
      ['list_instances', 'restart_instance', 'stop_kernel'].includes(call.command)
    ),
    '正常启动不能再走已无调用方的 enablePlugin/restart_instance 死分支'
  );
  assert.ok(!calls.some((call) => call.command === 'get_status' && calls.indexOf(call) < calls.indexOf(startCall)), '启动前不应再跑 enablePlugin 的状态检查');
});

test('startWorkbench 失败时返回 false 且保留 start_kernel 调用证据', async () => {
  reset();
  failStart = true;
  const started = await startWorkbench({ openWindow: true });
  assert.equal(started, false, '启动失败应返回 false');
  assert.equal(
    calls.filter((call) => call.command === 'start_kernel').length,
    1,
    '失败路径只发起一次 start_kernel'
  );
  assert.ok(
    calls.some((call) => call.command === 'harness_open_loading'),
    'openWindow=true 应打开加载占位窗口'
  );
  assert.equal(store.starting, false, '失败后必须释放 starting 状态');
  assert.ok(
    !calls.some((call) => call.command === 'restart_instance'),
    '失败路径也不能回退到重启死分支'
  );
});

test('startWorkbench 忽略旧 enablePlugin 选项，不触发确认框或重启命令', async () => {
  reset();
  const started = await startWorkbench({
    openWindow: false,
    enablePlugin: () => {
      throw new Error('旧的 enablePlugin 死路径不应再被调用');
    },
  });
  assert.equal(started, true);
  assert.ok(!calls.some((call) => call.command === 'restart_instance'));
});
