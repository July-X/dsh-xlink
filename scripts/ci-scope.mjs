// Resolve one conservative scope for the entire Desktop CI run, before native runners are assigned.
import { execFileSync } from 'node:child_process';
import { appendFileSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { planImpact, resolveChangedFiles } from './test-impact.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
export const FULL_SCOPE = ':full';
const SHA = /^[a-f0-9]{40}$/i;
const CI_WORKFLOW = '.github/workflows/desktop-ci.yml';

function git(root, args) {
  return execFileSync('git', args, { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
}

function isAncestor(root, sha, head) {
  if (!SHA.test(sha ?? '') || !SHA.test(head ?? '') || sha === head) return false;
  try {
    git(root, ['merge-base', '--is-ancestor', sha, head]);
    return true;
  } catch {
    return false;
  }
}

function usesScopeGate(root, sha) {
  try {
    return git(root, ['show', `${sha}:${CI_WORKFLOW}`]).includes('node scripts/ci-scope.mjs');
  } catch {
    return false;
  }
}

export function selectCIBaseline({ eventName, event, head, runs = [], root = ROOT }) {
  if (eventName === 'pull_request') {
    const base = event?.pull_request?.base?.sha;
    return isAncestor(root, base, head) ? base : FULL_SCOPE;
  }
  if (eventName !== 'push' || event?.ref !== 'refs/heads/main') return FULL_SCOPE;

  // Only a successful main push with this gate is evidence of prior coverage.
  // A cancelled, pending or unrelated run must never advance the checked base.
  // API results can be out of order when an older job finishes after a newer one.
  const valid = runs.filter((run) =>
    run.event === 'push' && run.head_branch === 'main' &&
    run.status === 'completed' && run.conclusion === 'success' &&
    isAncestor(root, run.head_sha, head) && usesScopeGate(root, run.head_sha),
  );
  // Select the nearest validated ancestor; do not trust wall-clock completion order.
  let best = FULL_SCOPE;
  for (const run of valid) {
    if (best === FULL_SCOPE || isAncestor(root, best, run.head_sha)) best = run.head_sha;
  }
  return best;
}

function routingChanged(files) {
  return files.some((file) => [
    CI_WORKFLOW, 'scripts/ci-scope.mjs', 'scripts/check-quality-results.mjs',
    'scripts/test-impact.mjs',
  ].includes(file));
}

export function resolveCIScope({ base, root = ROOT }) {
  let resolved = resolveChangedFiles({ root, baseRef: base });
  // A change to the dispatcher or its acceptance gate must exercise every lane.
  if ((resolved.warning || routingChanged(resolved.changedFiles)) && base !== FULL_SCOPE) {
    base = FULL_SCOPE;
    resolved = resolveChangedFiles({ root, baseRef: base });
  }
  const impact = planImpact({ root, changedFiles: resolved.changedFiles });
  const nativeUi = resolved.changedFiles.some((file) =>
    ['package.json', 'pnpm-lock.yaml', 'pnpm-workspace.yaml'].includes(file) ||
    /^vite\.config\.(?:mjs|js|ts)$/.test(file),
  );
  return { base, ...impact.groups, native_ui: nativeUi };
}

function successfulMainRuns(repository) {
  // gh is available on Ubuntu; actions:read is scoped to this job. On API failure,
  // fall back to full checks rather than treating missing history as coverage.
  try {
    const raw = execFileSync('gh', ['api', '--method', 'GET',
      `repos/${repository}/actions/workflows/desktop-ci.yml/runs`,
      '-f', 'branch=main', '-f', 'event=push', '-f', 'status=success', '-f', 'per_page=30'],
    { encoding: 'utf8', timeout: 30000, stdio: ['ignore', 'pipe', 'pipe'] });
    const data = JSON.parse(raw);
    return Array.isArray(data.workflow_runs) ? data.workflow_runs : [];
  } catch {
    console.warn('CI coverage history unavailable; using full validation.');
    return [];
  }
}

function main() {
  const event = JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH, 'utf8'));
  const eventName = process.env.GITHUB_EVENT_NAME;
  const head = git(ROOT, ['rev-parse', 'HEAD']);
  const runs = eventName === 'push' ? successfulMainRuns(process.env.GITHUB_REPOSITORY) : [];
  const base = selectCIBaseline({ eventName, event, head, runs });
  const scope = resolveCIScope({ base });
  console.log(JSON.stringify(scope, null, 2));
  appendFileSync(process.env.GITHUB_OUTPUT,
    Object.entries(scope).map(([key, value]) => `${key}=${value}\n`).join(''));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
