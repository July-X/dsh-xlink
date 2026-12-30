import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

// 真实 UI 的「重启并继续」必须走后端 restart_instance（deferStart）：记录复探与
// 慢启动保留都在同一把生命周期锁内完成，不能再绕过它直接 stop_kernel→start_kernel。
const store = readFileSync('ui/src/store.js', 'utf8');
const commands = readFileSync('src-tauri/src/commands.rs', 'utf8');

test('startWorkbench 重启流程调用 restart_instance deferStart 而不是直接 stop_kernel', () => {
  const start = store.indexOf('if (restart) {');
  assert.ok(start >= 0, 'startWorkbench 必须保留 restart 分支');
  const end = store.indexOf('if (enablePlugin)', start);
  assert.ok(end > start, 'restart 分支之后应接 enablePlugin');
  const block = store.slice(start, end);
  assert.match(
    block,
    /invoke\('list_instances'\)/,
    '需要解析当前默认实例 id 才能调用 restart_instance'
  );
  assert.match(
    block,
    /invoke\('restart_instance',\s*\{\s*id,\s*deferStart:\s*true\s*\}\)/s,
    '重启必须先走 restart_instance（deferStart）做复探并停止旧实例'
  );
  assert.doesNotMatch(block, /stop_kernel/, '重启分支不能再绕过复探直接 stop_kernel');
  assert.match(
    block,
    /if \(stopped && stopped\.warning\)/,
    '慢启动被保留（warning）时必须中止后续启用插件并提示用户'
  );
});

test('restart_instance 命令在同一把 lifecycle_mutex 内探测、决策、停止并可选启动', () => {
  const start = commands.indexOf('fn restart_instance_locked(');
  assert.ok(start >= 0, '缺少 restart_instance_locked');
  const after = commands.slice(start);
  const end = after.indexOf('pub async fn restart_instance(');
  assert.ok(end > 0);
  const lockedBody = after.slice(0, end);
  const lockCall = commands.indexOf('pub async fn restart_instance(');
  const commandBody = commands.slice(lockCall, lockCall + 1400);
  assert.match(
    commandBody,
    /let _guard = crate::lock\(shell::instance::lifecycle_mutex\(\)\);/,
    'restart_instance 命令必须持有生命周期锁'
  );
  assert.match(
    commandBody,
    /restart_instance_locked\(&app, &data_dir, &id, defer_start\)/,
    '锁内一次完成探测 + 停止 + 可选启动'
  );
  assert.match(commandBody, /defer_start: Option<bool>/, '支持 UI 的 deferStart 分步重启');
  assert.match(
    lockedBody,
    /RestartIdentity::SameInstance/,
    '复探必须区分 Gone / Unknown / SameInstance'
  );
  assert.match(lockedBody, /reprobe_restart_candidate/, '显式重启前要再次复探');
});
