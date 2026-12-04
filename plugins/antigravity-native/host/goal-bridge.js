import { randomBytes, randomUUID, timingSafeEqual } from "node:crypto";
import { once } from "node:events";
import { createServer } from "node:http";
import { createRequire } from "node:module";

const tool = "get_goal";
const maxResult = 48 * 1024;
const denied = { isError: true, content: [{ type: "text", text: "The DSH goal tool is unavailable in this turn." }] };

export function goalPresetPlugin(ctx, ownsSession) {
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
    if (call.agent && ownsSession(call.agent.session) && call.name !== tool) {
      return "This Gemini preset only permits reading the DSH goal.";
    }
  }));
  return { id: "tool-goal", name };
}

export async function openGoalBridge(agent, isActive, turnSignal) {
  const tools = agent.ctx?.tools;
  const cwd = agent.session.header.cwd;
  if (!cwd || typeof tools?.get !== "function" || typeof tools.execute !== "function") return;
  const definition = tools.get(tool, agent);
  if (!definition) return;

  const secret = randomBytes(16).toString("hex");
  const token = Buffer.from(`Bearer ${secret}`);
  const controller = new AbortController();
  const signal = turnSignal ? AbortSignal.any([turnSignal, controller.signal]) : controller.signal;
  const active = () => !signal.aborted && isActive() && agent.session.header.cwd === cwd;
  let busy = false;
  const server = createServer({ headersTimeout: 5_000, requestTimeout: 5_000 }, async (request, response) => {
    const received = Buffer.from(request.headers.authorization ?? "");
    const permitted = request.method === "POST" && request.url === "/goal"
      && received.length === token.length && timingSafeEqual(received, token);
    let result = denied;
    if (permitted && active() && !busy) {
      busy = true;
      try {
        // The selected registry applies DSH policy to the exact current Agent.
        // ACP already owns the tool journal, so no synthetic DSH model step is written.
        if (tools.get(tool, agent) === definition) {
          const batch = await tools.execute({
            agent, signal,
            calls: [{ type: "tool-call", id: randomUUID(), name: tool, arguments: "{}" }],
          });
          const outcome = batch.results[0]?.result;
          const content = outcome?.content.filter((block) => block.type === "text");
          if (active() && content?.length) result = { isError: outcome.isError === true, content };
        }
      } catch {
        // Policy rejection and a disappearing registry both fail closed.
      } finally {
        busy = false;
      }
    }
    const body = JSON.stringify(result);
    response.writeHead(permitted ? 200 : 403, { "content-type": "application/json", connection: "close" });
    response.end(Buffer.byteLength(body) <= maxResult ? body : JSON.stringify(denied));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  server.unref();
  return {
    target: { port: server.address().port, secret },
    close() {
      controller.abort();
      server.close();
      server.closeAllConnections();
    },
  };
}
