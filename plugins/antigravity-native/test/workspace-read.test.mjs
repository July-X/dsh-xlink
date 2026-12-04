import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { openGoalBridge } from "../host/goal-bridge.js";

test("the DSH dispatcher can read only through the active Agent's turn", async () => {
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
          return name === "read_workspace_file" ? definition : undefined;
        },
        async execute({ agent: observed, signal, calls: [call] }) {
          assert.equal(observed, agent);
          dispatches += 1;
          if (!policyAllows) return { results: [] };
          beforeExecute();
          const text = await definition.execute(JSON.parse(call.arguments), {
            agent: dispatchAgent ?? agent, callId: call.id, signal,
          });
          return { results: [{ result: { content: [{ type: "text", text }] } }] };
        },
      },
    },
  };
  let bridge;
  try {
    assert.equal(await openGoalBridge(agent, () => active, undefined, {}), undefined);
    const ticket = "ba".repeat(16);
    bridge = await openGoalBridge(agent, () => active, undefined, { workspaceRead: true }, async key => {
      assert.equal(key, ticket);
      reads += 1;
      return "fixture text";
    });
    assert.equal(bridge.target.goal, false);
    assert.equal(bridge.target.workspaceRead, true);
    const call = async (secret = bridge.target.secret) => {
      const response = await fetch(`http://127.0.0.1:${bridge.target.port}/workspace`, {
        method: "POST", headers: { authorization: `Bearer ${secret}` },
        body: JSON.stringify({ file_path: "file.txt", ticket }),
      });
      return { status: response.status, body: await response.json() };
    };
    assert.equal((await call("other-secret")).status, 403);
    assert.equal(dispatches, 0);
    const initial = await call();
    assert.equal(initial.body.content[0].text, "fixture text");
    assert.equal(initial.body.isError, false);
    policyAllows = false;
    assert.equal((await call()).body.isError, true);
    policyAllows = true;
    beforeExecute = () => { events.push({ type: "workspace-root/change", data: { cwd: "other-project" } }); };
    assert.equal((await call()).body.isError, true);
    assert.equal(dispatches, 3);
    assert.equal((await call()).body.isError, true);
    assert.equal(dispatches, 3);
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
    assert.equal(dispatches, 5);
  } finally {
    bridge?.close();
    process.argv[1] = entry;
    await rm(fixture, { recursive: true, force: true });
  }
  assert.equal(definition, undefined);
});
