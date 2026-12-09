import { spawnSync } from 'node:child_process';
import { readdirSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(process.argv[2]);
const ids = process.argv.slice(3);
if (!ids.length || ids.some((id) => !/^[a-f0-9]{12}$/.test(id) || !readdirSync(join(root, id)).includes('exit.txt'))) {
  throw new Error('Pass IDs of completed, audited trials whose functional diffs have been reviewed for safe fixture execution.');
}
function exec(command, args, cwd) {
  const result = spawnSync(command, args, { cwd, encoding: 'utf8', timeout: 60_000 });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(result.stderr || `${command} exited ${result.status}`);
  return result.stdout;
}
const input = [];
const scores = {};
for (const id of ids) {
  const repo = join(root, id, 'repo');
  const git = (...args) => exec('git', args, repo);
  const added = git('ls-files', '-z', '--others', '--exclude-standard').split('\0').filter(Boolean);
  if (added.length) git('add', '-N', '--', ...added);
  const diff = git('diff', '--no-ext-diff', '--no-textconv', '--no-renames', 'HEAD', '--', '.',
    ':(exclude,glob)**/*.md', ':(exclude,glob)**/*.html', ':(exclude,glob)**/*.mdc')
    .replace(/^index [a-f0-9]+\.\.[a-f0-9]+.*\n/gm, '')
    .replace(/\b[0-9a-f]{40}\b/g, '[redacted-ref]');
  const probe = JSON.parse(exec(process.execPath, [fileURLToPath(new URL('probe.mjs', import.meta.url)), repo], repo));
  scores[id] = probe.checks;
  input.push({ id, diff, artifacts: probe.artifacts });
}
writeFileSync(join(root, 'blind-input.json'), JSON.stringify(input, null, 2) + '\n');
writeFileSync(join(root, 'probe-scores.json'), JSON.stringify(scores, null, 2) + '\n');
