import { randomBytes, randomUUID, timingSafeEqual } from "node:crypto";
import { once } from "node:events";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const tool = "get_goal";
const terminalTools = new Set([
  "terminal", "bash", "pwsh", "terminal_open", "terminal_send", "terminal_read",
  "terminal_signal", "terminal_close", "terminal_list", "user_terminal_list", "user_terminal_read",
]);
const workspaceTools = [
  { route: "/workspace", name: "read_workspace_file", flag: "workspaceRead", fields: ["file_path"],
    description: "Read a small UTF-8 text file within the current DSH workspace." },
  { route: "/search", name: "search_workspace", flag: "workspaceSearch", fields: ["directory", "query"],
    description: "Find literal text in small UTF-8 source and documentation files in one Git workspace directory." },
];
const maxResult = 48 * 1024;
const denied = { isError: true, content: [{ type: "text", text: "The DSH tool is unavailable in this turn." }] };
// Bind only our registered definitions and active bridge calls; host tools can run unscoped.
const workspaceOwners = new WeakMap();
const dispatchOwners = new Map();

export function presetToolGuard(ctx, ownsSession, settings) {
  const workspaceEnabled = () => workspaceTools.some(({ flag }) => settings?.[flag] === true);
  const tools = ctx.get?.("tools");
  if (typeof tools?.guard !== "function" || typeof ctx.effect !== "function") return;
  const name = "@deepseek-ai/dsh-tool-goal";
  let plugin;
  if (settings?.goalTool === true && ctx.get?.("goals")) {
    try {
      createRequire(process.argv[1]).resolve(name);
      plugin = { id: "tool-goal", name };
    } catch {
      // Workspace operations can still use the host guard without the goal package.
    }
  }
  const bridgeConfigured = Boolean(plugin) || workspaceEnabled();
  const goalEnabled = () => Boolean(plugin) && settings.goalTool === true;
  let active = false;
  ctx.effect(() => {
    try {
      const remove = tools.guard((call) => {
        if (!active) return;
        const owner = dispatchOwners.get(call.callId) ?? workspaceOwners.get(call.definition);
        if (owner && (call.agent !== owner || !ownsSession(owner.session))) {
          return "This Gemini tool requires its current Agent and session.";
        }
        if (call.agent && ownsSession(call.agent.session)) {
          if ((goalEnabled() || workspaceEnabled()) && !(call.name === tool && goalEnabled())
              && !workspaceTools.some(({ name, flag }) => name === call.name && settings[flag] === true)) {
            return "This Gemini preset permits only its enabled read-only tools.";
          }
          if (terminalTools.has(call.name)) return "DSH terminal tools are unavailable in the Gemini preset.";
        }
      });
      if (typeof remove !== "function") return;
      active = true;
      return () => {
        active = false;
        remove();
      };
    } catch {
      // An unproven guard cannot expose preset operations.
    }
  });
  return { plugin, active: () => active && bridgeConfigured, goalReady: () => active && goalEnabled() };
}

export async function openGoalBridge(agent, isActive, turnSignal, settings = {}, runWorkspace) {
  const tools = agent.ctx?.tools;
  const cwd = agent.session.header.cwd;
  const guardReady = () => settings.guardIsReady?.() === true;
  if (!guardReady() || !cwd || typeof tools?.get !== "function" || typeof tools.execute !== "function") return;
  const goalReady = () => settings.goalTool === true && settings.goalIsReady?.() === true;
  const goal = goalReady() ? tools.get(tool, agent) : undefined;

  const secret = randomBytes(16).toString("hex");
  const token = Buffer.from(`Bearer ${secret}`);
  const controller = new AbortController();
  const signal = turnSignal ? AbortSignal.any([turnSignal, controller.signal]) : controller.signal;
  const active = () => guardReady() && !signal.aborted && isActive() && agent.session.header.cwd === cwd;
  const directoryChange = (events) => events?.findLastIndex(({ type }) => type === "workspace-root/change");
  const requested = workspaceTools.filter(({ flag }) => settings[flag] === true);
  const initialEvents = requested.length ? agent.session.snapshotEvents?.() : undefined;
  const directoryBinding = directoryChange(initialEvents);
  // DSH's working-directory projection uses the header and committed workspace-root events.
  const workspaceActive = () => active()
    && (directoryBinding === -1 || initialEvents?.[directoryBinding]?.data?.cwd === cwd)
    && directoryChange(agent.session.snapshotEvents?.()) === directoryBinding;
  const permits = new Map();
  const workspace = new Map();
  if (requested.length && typeof runWorkspace === "function"
      && typeof tools.register === "function" && workspaceActive()) {
    try {
      const entry = createRequire(process.argv[1]).resolve("@deepseek-ai/dsh-tools");
      const { defineTool } = await import(pathToFileURL(entry).href);
      for (const { route, name, fields, description } of requested) {
        let remove;
        try {
          const definition = defineTool({
            name, description,
            parameters: Object.fromEntries(fields.map(field => [field, { type: "string", required: true }])),
            output: { schema: { type: "string" }, render: (_args, text) => [{ type: "text", text }] },
            async execute(args, exec) {
              const permit = permits.get(exec.callId);
              if (exec.agent !== agent || permit?.name !== name || !workspaceActive()
                  || !fields.every(field => args[field] === permit.args[field])) {
                throw new Error("Workspace tool denied");
              }
              permits.delete(exec.callId);
              const text = await runWorkspace(permit.ticket, exec.signal);
              if (!workspaceActive()) throw new Error("Workspace tool denied");
              return text;
            },
          });
          remove = tools.register(definition);
          if (typeof remove === "function" && tools.get(name, agent) === definition) {
            workspaceOwners.set(definition, agent);
            workspace.set(route, { name, fields, definition, remove });
            continue;
          }
        } catch {
          // The kernel can decline one operation without disabling the others.
        }
        if (typeof remove === "function") remove();
      }
    } catch {
      // Missing tool registration support leaves the workspace operations unavailable.
    }
  }
  if (!goal && !workspace.size) return;
  const removeWorkspace = () => {
    for (const { remove } of workspace.values()) remove();
  };
  let busy = false;
  const server = createServer({ headersTimeout: 5_000, requestTimeout: 5_000 }, async (request, response) => {
    const received = Buffer.from(request.headers.authorization ?? "");
    const operation = workspace.get(request.url);
    const permitted = request.method === "POST" && (operation || request.url === "/goal" && goal)
      && received.length === token.length && timingSafeEqual(received, token);
    let result = denied;
    if (permitted && active() && !busy) {
      busy = true;
      const id = randomUUID();
      try {
        // The selected registry applies DSH policy to the exact current Agent.
        // ACP already owns the tool journal, so no synthetic DSH model step is written.
        const name = operation?.name ?? tool;
        const allowed = operation ? workspaceActive : () => active() && goalReady();
        if (operation && allowed()) {
          let size = 0;
          const chunks = [];
          for await (const chunk of request) {
            size += chunk.length;
            if (size > 8192) throw new Error("Workspace tool denied");
            chunks.push(chunk);
          }
          const { ticket, ...args } = JSON.parse(Buffer.concat(chunks));
          if (Object.keys(args).length === operation.fields.length
              && operation.fields.every(field => typeof args[field] === "string")
              && typeof ticket === "string" && /^[0-9a-f]{32}$/.test(ticket)) {
            permits.set(id, { name, args, ticket });
          }
        }
        if (allowed() && tools.get(name, agent) === (operation?.definition ?? goal) && (!operation || permits.has(id))) {
          dispatchOwners.set(id, agent);
          const batch = await tools.execute({
            agent, signal,
            calls: [{ type: "tool-call", id, name,
              arguments: JSON.stringify(permits.get(id)?.args ?? {}) }],
          });
          const outcome = batch.results[0]?.result;
          const content = outcome?.content.filter((block) => block.type === "text");
          if (allowed() && content?.length) result = { isError: outcome.isError === true, content };
        }
      } catch {
        // Policy rejection and a disappearing registry both fail closed.
      } finally {
        dispatchOwners.delete(id);
        permits.clear();
        busy = false;
      }
    }
    const body = JSON.stringify(result);
    response.writeHead(permitted ? 200 : 403, { "content-type": "application/json", connection: "close" });
    response.end(Buffer.byteLength(body) <= maxResult ? body : JSON.stringify(denied));
  });
  server.listen(0, "127.0.0.1");
  try {
    await once(server, "listening");
  } catch (error) {
    removeWorkspace();
    throw error;
  }
  server.unref();
  return {
    target: { port: server.address().port, secret,
      ...(workspace.size ? { goal: Boolean(goal), workspaceRead: workspace.has("/workspace"),
        workspaceSearch: workspace.has("/search") } : {}) },
    close() {
      controller.abort();
      removeWorkspace();
      server.close();
      server.closeAllConnections();
    },
  };
}
