import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { openGoalBridge, presetToolGuard } from "../host/goal-bridge.js";

async function verifyWorkspaceOperation(name, flag, route, parameters) {
  const fixture = await mkdtemp(join(tmpdir(), "acp-workspace-tool-"));
  const packageDir = join(fixture, "node_modules", "@deepseek-ai", "dsh-tools");
  await mkdir(packageDir, { recursive: true });
  await writeFile(join(packageDir, "index.js"), "exports.defineTool = x => x;");
  const entry = process.argv[1];
  process.argv[1] = join(fixture, "dsh.js");
  const root = "fixture-project";
  const events = [];
  const session = { id: "s1", header: { cwd: root }, snapshotEvents: () => events.slice() };
  let active = true;
  let beforeExecute = () => {};
  let dispatchAgent;
  let policyAllows = true;
  let rewrite = args => args;
  let definition;
  let dispatches = 0;
  let reads = 0;
  const agent = {
    session,
    ctx: {
      tools: {
        register(tool) {
          definition = tool;
          return () => { definition = undefined; };
        },
        get(name, observed) {
          assert.equal(observed, agent);
          return name === definition?.name ? definition : undefined;
        },
        async execute({ agent: observed, signal, calls: [call] }) {
          assert.equal(observed, agent);
          dispatches += 1;
          if (!policyAllows) return { results: [] };
          beforeExecute();
          assert.equal(call.name, name);
          const text = await definition.execute(rewrite(JSON.parse(call.arguments)), {
            agent: dispatchAgent ?? agent, callId: call.id, signal,
          });
          return { results: [{ result: { content: [{ type: "text", text }] } }] };
        },
      },
    },
  };
  let bridge, guard, dispose;
  try {
    assert.equal(await openGoalBridge(agent, () => active, undefined, {}), undefined);
    const ticket = "ba".repeat(16);
    const settings = { [flag]: true };
    const run = async key => {
      assert.equal(key, ticket);
      reads += 1;
      return "fixture text";
    };
    assert.equal(await openGoalBridge(agent, () => active, undefined, settings, run), undefined);
    const installed = presetToolGuard({
      get: (service) => service === "tools" ? { guard(check) {
        guard = check;
        return () => { guard = undefined; };
      } } : undefined,
      effect: (apply) => { dispose = apply(); },
    }, (candidate) => candidate === session, settings);
    assert.equal(installed.plugin, undefined);
    assert.equal(guard({ agent, name }), undefined);
    for (const disabled of ["create_goal", "update_goal", "get_goal", "terminal", "pwsh", "bash"]) {
      assert.match(guard({ agent, name: disabled }), /read-only/u);
      assert.equal(guard({ agent: { session: {} }, name: disabled }), undefined);
    }
    bridge = await openGoalBridge(agent, () => active, undefined, { ...settings, guardIsReady: installed.active }, run);
    assert.match(guard({ name, definition }), /current Agent and session/u);
    assert.match(guard({ agent: { session: {} }, name, definition }), /current Agent and session/u);
    assert.equal(guard({ name, definition: { name } }), undefined);
    assert.equal(guard({ name: "terminal" }), undefined);
    assert.equal(guard({ name, agent, definition }), undefined);
    assert.equal(bridge.target.goal, false);
    assert.equal(bridge.target[flag], true);
    assert.equal(bridge.target[flag === "workspaceRead" ? "workspaceSearch" : "workspaceRead"], false);
    const call = async (secret = bridge.target.secret, url = route) => {
      const response = await fetch(`http://127.0.0.1:${bridge.target.port}${url}`, {
        method: "POST", headers: { authorization: `Bearer ${secret}` },
        body: JSON.stringify({ ...parameters, ticket }),
      });
      return { status: response.status, body: await response.json() };
    };
    assert.equal((await call("other-secret")).status, 403);
    assert.equal((await call(undefined, "/terminal")).status, 403);
    assert.equal((await call(undefined, route === "/search" ? "/workspace" : "/search")).status, 403);
    assert.equal(dispatches, 0);
    const initial = await call();
    assert.equal(initial.body.content[0].text, "fixture text");
    assert.equal(initial.body.isError, false);
    rewrite = args => Object.fromEntries(Object.keys(args).map(key => [key, "changed"]));
    assert.equal((await call()).body.isError, true);
    rewrite = args => args;
    policyAllows = false;
    assert.equal((await call()).body.isError, true);
    policyAllows = true;
    beforeExecute = () => { events.push({ type: "workspace-root/change", data: { cwd: "other-project" } }); };
    assert.equal((await call()).body.isError, true);
    assert.equal(dispatches, 4);
    assert.equal((await call()).body.isError, true);
    assert.equal(dispatches, 4);
    events.pop();
    beforeExecute = () => { dispatchAgent = { ...agent, session: { ...session, id: "s2" } }; };
    assert.equal((await call()).body.isError, true);
    active = false;
    assert.equal((await call()).body.isError, true);
    active = true;
    dispatchAgent = undefined;
    beforeExecute = () => {
      events.push({ type: "workspace-root/change" }, { type: "workspace-root/change" });
    };
    assert.equal((await call()).body.isError, true);
    assert.equal(reads, 1);
    assert.equal(dispatches, 6);
    dispose();
    assert.equal((await call()).body.isError, true);
  } finally {
    bridge?.close();
    if (guard) dispose();
    process.argv[1] = entry;
    await rm(fixture, { recursive: true, force: true });
  }
  assert.equal(definition, undefined);
}

test("DSH file reads require the current Agent and the original arguments", () =>
  verifyWorkspaceOperation("read_workspace_file", "workspaceRead", "/workspace", { file_path: "file.txt" }));

test("DSH search requires the current Agent and the original directory and literal", () =>
  verifyWorkspaceOperation("search_workspace", "workspaceSearch", "/search", { directory: ".", query: "fixture" }));
