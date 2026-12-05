import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { test } from 'node:test';
import { finishSearchChild } from './fixtures/gemini-search-acp.mjs';

for (const [label, script, forced] of [
  ['exits on stdin EOF', 'process.stdin.resume()', false],
  ['is terminated after ignoring stdin EOF', 'setInterval(() => {}, 1000)', true],
]) {
  test('owned MCP fixture ' + label, async () => {
    const child = spawn(process.execPath, ['-e', script], { stdio: ['pipe', 'ignore', 'ignore'], windowsHide: true });
    const closed = new Promise((resolve, reject) => {
      child.once('error', reject);
      child.once('close', (code, signal) => resolve({ code, signal }));
    });
    try {
      const exit = await finishSearchChild(child, closed);
      assert.equal(exit.pid, child.pid);
      assert.equal(exit.forced, forced);
      if (!forced) assert.equal(exit.code, 0);
      assert.throws(() => process.kill(exit.pid, 0), { code: 'ESRCH' });
    } finally {
      if (child.exitCode === null && child.signalCode === null) child.kill();
    }
  });
}
