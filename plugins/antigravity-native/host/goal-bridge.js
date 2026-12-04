import { randomBytes, randomUUID, timingSafeEqual } from "node:crypto";
import { once } from "node:events";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const tool = "get_goal";
const workspaceTool = "read_workspace_file";
const maxResult = 48 * 1024;
const denied = { isError: true, content: [{ type: "text", text: "The DSH tool is unavailable in this turn." }] };

export function goalPresetPlugin(ctx, ownsSession, workspaceRead) {
  const tools = ctx.get?.("tools");
  if (typeof tools?.guard !== "function" || !ctx.get?.("goals")) return;
  const name = "@deepseek-ai/dsh-tool-goal";
  try {
    createRequire(process.argv[1]).resolve(name);
  } catch {
    return;
  }
  // DSH mounts its goal tools as one plugin. The preset permits just the read.
  ctx.effect(() => tools.guard((call) => {
    if (call.agent && ownsSession(call.agent.session)
        && call.name !== tool && !(workspaceRead && call.name === workspaceTool)) {
      return "This Gemini preset permits only its enabled read-only tools.";
    }
  }));
  return { id: "tool-goal", name };
}

export async function openGoalBridge(agent, isActive, turnSignal, settings = { goalTool: true }, readFile) {
  const tools = agent.ctx?.tools;
  const cwd = agent.session.header.cwd;
  if (!cwd || typeof tools?.get !== "function" || typeof tools.execute !== "function") return;
  const goal = settings.goalTool === true ? tools.get(tool, agent) : undefined;

  const secret = randomBytes(16).toString("hex");
  const token = Buffer.from(`Bearer ${secret}`);
  const controller = new AbortController();
  const signal = turnSignal ? AbortSignal.any([turnSignal, controller.signal]) : controller.signal;
  const active = () => !signal.aborted && isActive() && agent.session.header.cwd === cwd;
  const directoryChange = (events) => events?.findLastIndex(({ type }) => type === "workspace-root/change");
  const initialEvents = settings.workspaceRead === true ? agent.session.snapshotEvents?.() : undefined;
  const directoryBinding = directoryChange(initialEvents);
  // DSH's working-directory projection uses the header and committed workspace-root events.
  const workspaceActive = () => active()
    && (directoryBinding === -1 || initialEvents?.[directoryBinding]?.data?.cwd === cwd)
    && directoryChange(agent.session.snapshotEvents?.()) === directoryBinding;
  const permits = new Map();
  let workspace;
  let removeWorkspace;
  if (settings.workspaceRead === true && typeof readFile === "function"
      && typeof tools.register === "function" && workspaceActive()) {
    try {
      const entry = createRequire(process.argv[1]).resolve("@deepseek-ai/dsh-tools");
      const { defineTool } = await import(pathToFileURL(entry).href);
      workspace = defineTool({
        name: workspaceTool,
        description: "Read a small UTF-8 text file within the current DSH workspace.",
        parameters: { file_path: { type: "string", required: true } },
        output: { schema: { type: "string" }, render: (_args, text) => [{ type: "text", text }] },
        async execute({ file_path }, exec) {
          const permit = permits.get(exec.callId);
          if (exec.agent !== agent || permit?.path !== file_path || !workspaceActive()) {
            throw new Error("Workspace read denied");
          }
          permits.delete(exec.callId);
          const text = await readFile(permit.ticket, exec.signal);
          if (!workspaceActive()) throw new Error("Workspace read denied");
          return text;
        },
      });
      removeWorkspace = tools.register(workspace);
      if (typeof removeWorkspace !== "function" || tools.get(workspaceTool, agent) !== workspace) {
        workspace = undefined;
      }
    } catch {
      workspace = undefined;
    }
  }
  if (!workspace) {
    if (typeof removeWorkspace === "function") removeWorkspace();
    removeWorkspace = undefined;
  }
  if (!goal && !workspace) return;
  let busy = false;
  const server = createServer({ headersTimeout: 5_000, requestTimeout: 5_000 }, async (request, response) => {
    const received = Buffer.from(request.headers.authorization ?? "");
    const isWorkspace = request.url === "/workspace";
    const permitted = request.method === "POST" && (isWorkspace ? workspace : request.url === "/goal" && goal)
      && received.length === token.length && timingSafeEqual(received, token);
    let result = denied;
    if (permitted && active() && !busy) {
      busy = true;
      try {
        // The selected registry applies DSH policy to the exact current Agent.
        // ACP already owns the tool journal, so no synthetic DSH model step is written.
        const name = isWorkspace ? workspaceTool : tool;
        const allowed = isWorkspace ? workspaceActive : active;
        const id = randomUUID();
        if (isWorkspace && allowed()) {
          let size = 0;
          const chunks = [];
          for await (const chunk of request) {
            size += chunk.length;
            if (size > 8192) throw new Error("Workspace read denied");
            chunks.push(chunk);
          }
          const { file_path, ticket } = JSON.parse(Buffer.concat(chunks));
          if (typeof file_path === "string" && typeof ticket === "string" && /^[0-9a-f]{32}$/.test(ticket)) {
            permits.set(id, { path: file_path, ticket });
          }
        }
        if (allowed() && tools.get(name, agent) === (isWorkspace ? workspace : goal) && (!isWorkspace || permits.has(id))) {
          const batch = await tools.execute({
            agent, signal,
            calls: [{ type: "tool-call", id, name,
              arguments: isWorkspace ? JSON.stringify({ file_path: permits.get(id).path }) : "{}" }],
          });
          const outcome = batch.results[0]?.result;
          const content = outcome?.content.filter((block) => block.type === "text");
          if (allowed() && content?.length) result = { isError: outcome.isError === true, content };
        }
      } catch {
        // Policy rejection and a disappearing registry both fail closed.
      } finally {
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
    removeWorkspace?.();
    throw error;
  }
  server.unref();
  return {
    target: { port: server.address().port, secret,
      ...(workspace ? { goal: Boolean(goal), workspaceRead: true } : {}) },
    close() {
      controller.abort();
      removeWorkspace?.();
      server.close();
      server.closeAllConnections();
    },
  };
}
