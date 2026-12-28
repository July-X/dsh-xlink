// 日志分类：「全屏」弹窗与主面板的左栏都要按用途分桶（内核 / 安装 / 插件 /
// 环境 / 维护 / 其它）。判据来自日志文件名 `name` 段，与 build 类型 / 实例 id /
// 日期都无关，避免一次构建多实例就把同一类日志拆到不同桶。
import assert from 'node:assert/strict';
import test from 'node:test';

const core = {
  invoke() {
    return Promise.reject(new Error('not used in this test'));
  },
  Channel: class {
    onmessage = null;
  },
};

globalThis.window = { __TAURI__: { core }, navigator: { userAgent: 'node' } };
globalThis.document = {
  hidden: false,
  createElement: () => ({}),
  createElementNS: () => ({}),
  createTextNode: () => ({}),
  createComment: () => ({}),
  querySelector: () => null,
  addEventListener() {},
  removeEventListener() {},
  body: { classList: { toggle() {} } },
};
Object.defineProperty(globalThis, 'navigator', {
  configurable: true,
  value: { userAgent: 'node' },
});

test('parseLogFilename extracts the logical name from every supported format', async () => {
  const { parseLogFilename } = await import('../src/logs/logs.js');

  // 壳级三段格式（kind / name / date）
  assert.equal(parseLogFilename('release-kernel-2026-09-24.log').name, 'kernel');
  assert.equal(parseLogFilename('dev-plugin-wiring-2026-09-24.log').name, 'plugin-wiring');
  assert.equal(parseLogFilename('release-pnpm-install-1735123456-2026-09-24.log').name, 'pnpm-install-1735123456');
  assert.equal(parseLogFilename('release-node-install-2026-09-24.log').name, 'node-install');
  assert.equal(parseLogFilename('release-shell-update-cleanup-2026-09-24.log').name, 'shell-update-cleanup');

  // 实例感知五段格式（kind / family / instance_id / name / date）
  assert.equal(parseLogFilename('release-dsh-default-kernel-2026-09-24.log').name, 'kernel');
  assert.equal(parseLogFilename('dev-dsh-default-dev-kernel-2026-09-24.log').name, 'kernel');
  assert.equal(parseLogFilename('dev-mcode-mcode-aBcDeF123_45-67890abCD-kernel-2026-09-24.log').name, 'kernel');
  assert.equal(parseLogFilename('dev-mcode-mcode-0123456789abcdef0123456789abcdef-kernel-2026-09-24.1.log').name, 'kernel');
  assert.equal(parseLogFilename('dev-mcode-install-2026-09-24.log').name, 'mcode-install');
  assert.equal(parseLogFilename('dev-mcode-ponytail-2026-09-24.log').name, 'mcode-ponytail');
  assert.equal(parseLogFilename('dev-mcode-memory-2026-09-24.log').name, 'mcode-memory');
  assert.equal(parseLogFilename('dev-mcode-lifecycle-2026-09-24.log').name, 'mcode-lifecycle');
  assert.equal(
    parseLogFilename('release-dsh-default-install-0.1.2-rc.6-2026-09-24.log').name,
    'install-0.1.2-rc.6',
    '带 `-` 的逻辑名不能被日期前缀截断',
  );

  // 单插件构建日志：`plugin-<id>` 必须把整个 id 当 name
  assert.equal(parseLogFilename('release-plugin-mcp-browser-2026-09-24.log').name, 'plugin-mcp-browser');

  // 旧命名（迁移前的轮转备份）也能跑通；分类只看 name 段，与扩展名无关
  assert.equal(parseLogFilename('release-kernel-2026-09-24.log.1').name, 'kernel');

  // 没有日期后缀的兜底：整个 stem 当 name，分类退回「其它」
  assert.equal(parseLogFilename('weird-file.log').name, 'weird-file');
});

test('来源筛选只排除可确认属于其他内核的日志，保留共享、旧格式和指定证据', async () => {
  const { filterLogFiles, logFileSource, selectedLogForSource } = await import('../src/logs/logs.js');
  const dsh = 'dev-dsh-default-dev-kernel-2026-09-24.log';
  const dshInstall = 'dev-dsh-default-dev-install-0.2.1-rc.3-2026-09-24.1.log';
  const dshInstallWithoutInstance = 'dev-dsh--install-0.2.1-rc.3-2026-09-24.log';
  const mcode = 'dev-mcode-mcode-aBcDeF123_45-67890abCD-kernel-2026-09-24.log';
  const mcodeInstall = 'dev-mcode-install-2026-09-24.log';
  const ponytail = 'dev-mcode-ponytail-2026-09-24.log';
  const memory = 'dev-mcode-memory-2026-09-24.log';
  const lifecycle = 'dev-mcode-lifecycle-2026-09-24.log';
  const shared = 'dev-node-install-2026-09-24.log';
  const historical = 'dev-kernel-2026-09-24.log.1';
  const malformed = 'dev-mcode-mcode-invalid-kernel-2026-09-24.log';
  const files = [dsh, dshInstall, mcode, mcodeInstall, ponytail, memory, lifecycle, shared, historical, malformed].map(name => ({ name }));
  const names = (source, pinned) => filterLogFiles(files, source, pinned).map(file => file.name);

  assert.equal(logFileSource(dsh), 'dsh');
  assert.equal(logFileSource(dshInstall), 'dsh');
  assert.equal(logFileSource(dshInstallWithoutInstance), 'dsh');
  assert.equal(logFileSource(mcode), 'mcode');
  assert.equal(logFileSource(mcodeInstall), 'mcode');
  assert.equal(logFileSource(ponytail), 'mcode');
  assert.equal(logFileSource(memory), 'mcode');
  assert.equal(logFileSource(lifecycle), 'mcode');
  assert.equal(logFileSource(shared), 'shared');
  assert.equal(logFileSource(historical), 'unknown');
  assert.equal(logFileSource(malformed), 'unknown');
  assert.deepEqual(names('dsh'), [dsh, dshInstall, shared, historical, malformed]);
  assert.deepEqual(names('mcode'), [mcode, mcodeInstall, ponytail, memory, lifecycle, shared, historical, malformed]);
  assert.deepEqual(names('shared'), [shared, historical, malformed]);
  assert.deepEqual(names('mcode', dsh), [dsh, mcode, mcodeInstall, ponytail, memory, lifecycle, shared, historical, malformed]);
  assert.deepEqual(names('unexpected'), files.map(file => file.name));
  assert.equal(selectedLogForSource(files, 'mcode', dsh), mcode);
  assert.equal(selectedLogForSource(files, 'mcode', dsh, dsh), dsh);
  assert.equal(selectedLogForSource([{ name: dsh }], 'mcode', dsh), '');
});

test('categorizeLogFile routes every file to the correct bucket', async () => {
  const { categorizeLogFile, LOG_CATEGORIES } = await import('../src/logs/logs.js');

  // 所有声明过的桶 ID 都必须能命中，否则 LOG_CATEGORIES 与实现脱节
  const ids = new Set(LOG_CATEGORIES.map((c) => c.id));

  const cases = [
    // 内核
    ['release-kernel-2026-09-24.log', 'kernel'],
    ['release-dsh-default-kernel-2026-09-24.log', 'kernel'],
    // 内核安装
    ['release-install-0.1.2-rc.6-2026-09-24.log', 'install'],
    ['release-dsh-default-install-0.1.2-rc.6-2026-09-24.log', 'install'],
    ['dev-mcode-install-2026-09-24.log', 'install'],
    // 插件接线
    ['release-plugin-wiring-2026-09-24.log', 'plugin-wiring'],
    ['dev-mcode-ponytail-2026-09-24.log', 'plugin-wiring'],
    ['dev-mcode-memory-2026-09-24.log', 'plugin-wiring'],
    // 插件构建（必须排在 plugin-wiring 之后判断）
    ['release-plugin-mcp-browser-2026-09-24.log', 'plugin'],
    ['dev-plugin-foo-bar-2026-09-24.log', 'plugin'],
    // pnpm 安装
    ['release-pnpm-install-1735123456-2026-09-24.log', 'pnpm-install'],
    // Node 安装
    ['release-node-install-2026-09-24.log', 'node-install'],
    // 更新清理
    ['release-shell-update-cleanup-2026-09-24.log', 'update-cleanup'],
    // 兜底
    ['release-unknown-thing-2026-09-24.log', 'other'],
  ];

  for (const [filename, expected] of cases) {
    const got = categorizeLogFile(filename);
    assert.equal(
      got,
      expected,
      `${filename} 应分到 ${expected}，实际分到 ${got}`,
    );
    assert.ok(ids.has(got), `${got} 不在 LOG_CATEGORIES 中（新增桶时忘了同步分类函数）`);
  }

  // `plugin-wiring` 必须**不能**被 `plugin-*` 吃掉（之前差点出过这种 bug）
  assert.equal(categorizeLogFile('release-plugin-wiring-2026-09-24.log'), 'plugin-wiring');
});

test('groupLogFiles groups, preserves within-group order, and drops empty buckets', async () => {
  const { groupLogFiles } = await import('../src/logs/logs.js');

  const files = [
    // 已按 list_log_files 的「基名逆序 + 代次升序」排好，组内必须保留该顺序
    { name: 'release-dsh-default-kernel-2026-09-24.log', size: 1024 },
    { name: 'release-dsh-default-kernel-2026-09-23.log', size: 2048 },
    { name: 'release-install-0.1.2-rc.6-2026-09-24.log', size: 512 },
    { name: 'release-plugin-wiring-2026-09-24.log', size: 256 },
    { name: 'release-plugin-mcp-browser-2026-09-24.log', size: 128 },
    { name: 'release-pnpm-install-1735123456-2026-09-24.log', size: 64 },
    { name: 'release-shell-update-cleanup-2026-09-24.log', size: 32 },
  ];

  const groups = groupLogFiles(files);

  // 空桶（这里：node-install）必须被丢掉，否则侧栏渲染出没有文件的「分类」标题
  const ids = groups.map((g) => g.id);
  assert.deepEqual(ids, ['kernel', 'install', 'plugin-wiring', 'plugin', 'pnpm-install', 'update-cleanup']);

  // 每组内部按 list_log_files 原顺序
  assert.deepEqual(
    groups[0].files.map((f) => f.name),
    ['release-dsh-default-kernel-2026-09-24.log', 'release-dsh-default-kernel-2026-09-23.log'],
    '内核组必须保留原排序',
  );

  // 空输入不抛异常，给空数组
  assert.deepEqual(groupLogFiles([]), []);
  assert.deepEqual(groupLogFiles(undefined), []);
});

// 执行两种查看器的实际筛选 handler + 偏好 watcher，而非仅断言源码出现 reset。
import { readFileSync } from 'node:fs';
import { computed, effectScope, reactive, ref, watch } from 'vue';

for (const viewer of ['LogModal.vue', 'LogViewerWindow.vue']) {
  test(`${viewer} 关闭体验立即解除筛选，重新开启也不恢复隐藏筛选`, async (t) => {
    const { filterLogFiles, selectedLogForSource } = await import('../src/logs/logs.js');
    const text = readFileSync(new URL(`../src/logs/${viewer}`, import.meta.url), 'utf8');
    const modal = viewer === 'LogModal.vue';
    const enabledName = modal ? 'mcodeExperience' : 'sourceFilterEnabled';
    const handler = text.match(/function setSource\(next\) \{[\s\S]*?\n\}/)[0];
    const watcher = text.match(new RegExp(`watch\\(${enabledName},[\\s\\S]*?\\n\\}, \\{ flush: 'sync' \\}\\);`))[0];
    const files = ref([
      { name: 'dev-dsh-default-dev-kernel-2026-09-24.log' },
      { name: 'dev-mcode-install-2026-09-24.log' },
    ]);
    const activeName = ref(files.value[0].name);
    const logModal = reactive({ files: files.value, activeName: activeName.value, missingEvidence: false });
    const source = ref('all');
    const enabled = ref(true);
    const pinnedName = ref('');
    const scope = effectScope();
    t.after(() => scope.stop());
    const select = (name) => { activeName.value = name; logModal.activeName = name; };
    const setSource = scope.run(() => new Function('watch', enabledName, 'source', 'files',
      'activeName', 'pinnedName', 'logModal', 'selectedLogForSource', 'switchFile', 'switchLogTab',
      `${handler}\n${watcher}\nreturn setSource;`)(watch, enabled, source, files,
      activeName, pinnedName, logModal, selectedLogForSource, select, select));
    const visible = computed(() => filterLogFiles(files.value, source.value, pinnedName.value));
    assert.match(text, /:source="source"/);
    assert.ok(text.includes(`:source-filter-enabled="${enabledName}"`));
    for (const filter of ['mcode', 'dsh', 'shared']) {
      setSource(filter);
      assert.equal(source.value, filter);
      enabled.value = false;
      assert.equal(source.value, 'all');
      assert.equal(visible.value.length, 2);
      assert.ok(activeName.value, '恢复全部后空选择应回退到可读文件');
      enabled.value = true;
      assert.equal(source.value, 'all');
    }
    pinnedName.value = files.value[0].name;
    select(pinnedName.value);
    setSource('mcode');
    enabled.value = false;
    assert.equal(activeName.value, pinnedName.value, '指定证据不能因关闭体验被切走');
    if (modal) {
      enabled.value = true;
      setSource('mcode');
      logModal.activeName = null;
      logModal.missingEvidence = true;
      enabled.value = false;
      assert.equal(source.value, 'all');
      assert.equal(logModal.activeName, null, '不存在的指定证据仍保留其缺失提示');
    }
  });
}

test('formatLogEntry extracts readable title, meta date, and source badge', async () => {
  const { formatLogEntry } = await import('../src/logs/logs.js');
  assert.deepEqual(
    formatLogEntry('dev-dsh-default-dev-kernel-2026-12-26.log'),
    { title: '2026-12-26', meta: '', badge: 'DeepSeek', source: 'dsh' },
  );
  assert.deepEqual(
    formatLogEntry('dev-mcode-mcode-mB1kxQLZhiS776s3XEpckQ-kernel-2026-12-26.1.log'),
    { title: '2026-12-26 #1', meta: '', badge: 'MiniMax', source: 'mcode' },
  );
  assert.deepEqual(
    formatLogEntry('dev-dsh--install-0.4.0-rc.1-2026-12-26.log'),
    { title: '0.4.0-rc.1', meta: '12-26', badge: 'DeepSeek', source: 'dsh' },
  );
  assert.deepEqual(
    formatLogEntry('release-plugin-mcp-browser-2026-09-24.log'),
    { title: 'mcp-browser', meta: '09-24', badge: '公共', source: 'shared' },
  );
  assert.deepEqual(
    formatLogEntry('weird-file.log'),
    { title: 'weird-file.log', meta: '', badge: '', source: 'unknown' },
  );
});
