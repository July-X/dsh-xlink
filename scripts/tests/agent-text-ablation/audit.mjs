import { readFileSync, readdirSync, statSync } from 'node:fs';
import { basename, join, resolve } from 'node:path';

const root = resolve(process.argv[2]);
const jsonl = (path) => readFileSync(path, 'utf8').trim().split(/\r?\n/).filter(Boolean).map((line) => JSON.parse(line));
for (const id of readdirSync(root).filter((name) => /^[0-9a-f]{12}$/.test(name))) {
  const run = join(root, id);
  const eventsPath = join(run, 'events.jsonl');
  const complete = readdirSync(run).includes('exit.txt');
  if (!complete && !process.argv.includes('--active')) continue;
  if (!readdirSync(run).includes('events.jsonl') || !statSync(eventsPath).size) continue;
  const profile = join(run, 'profile', 'sessions');
  const files = readdirSync(profile, { recursive: true }).filter((file) => basename(file).startsWith('rollout-'));
  if (files.length !== 1) throw new Error(`${id}: expected one fresh rollout, got ${files.length}`);
  const events = jsonl(eventsPath);
  const rollout = jsonl(join(profile, files[0]));
 const initial = rollout.find((event) => event.type === 'world_state')?.payload.state;
  const instructions = initial?.agents_md;
  const matchesRoot = instructions && resolve(instructions.directory) === join(run, 'repo')
    && instructions.text.trimEnd() === readFileSync(join(run, 'repo', 'AGENTS.md'), 'utf8').trimEnd();
  const skillBlocks = rollout.flatMap((event) => event.type === 'response_item' && event.payload.type === 'message'
    ? (event.payload.content ?? []).flatMap(({ text }) => text?.startsWith('<skills_instructions>') ? [text] : []) : []);
  const skillRoots = [...new Set(skillBlocks.flatMap((block) => block.match(/^[-] `r\d+` = .*$/gm) ?? []))];
  const skillNames = [...new Set(skillBlocks.flatMap((block) => [...block.matchAll(/^- ([^:\n]+): /gm)].map((m) => m[1])))];
  const commands = events.filter((event) => event.type === 'item.completed' && event.item.type === 'command_execution')
    .map(({ item }) => ({ command: item.command, exit: item.exit_code }));
  const actions = rollout.filter((event) => event.type === 'response_item' && event.payload.type === 'custom_tool_call')
    .map(({ payload }) => ({ name: payload.name, input: payload.input }));
  const tasks = rollout.filter((event) => event.type === 'event_msg' && event.payload.type === 'task_started');
 console.log(JSON.stringify({ id, complete, injectedRootBytes: Buffer.byteLength(initial?.agents_md?.text ?? ''),
    initialContextPresent: !!initial, matchesRoot: !!matchesRoot, commands, actions, skillRoots, skillNames, turns: tasks.length,
    otherToolTypes: [...new Set(events.filter((e) => e.item && e.item.type !== 'command_execution').map((e) => e.item.type))],
    usage: events.findLast((e) => e.type === 'turn.completed')?.usage }));
}
