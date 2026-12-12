import assert from "node:assert/strict";
import { createHash, randomUUID } from "node:crypto";
import { once } from "node:events";
import { existsSync } from "node:fs";
import { cp, mkdir, mkdtemp, readdir, realpath, rm, stat, symlink, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { connect, freePort, startKernel } from "./side-chat-p0-probe.mjs";

assert.ok(process.argv[2], "用法: node scripts/antigravity-native.probe.mjs <已安装的 DSH 内核目录>");
const kernelDir = await realpath(process.argv[2]);
const home = await mkdtemp(join(tmpdir(), "xlink-antigravity-probe-"));
const profile = join(home, "profiles/web");
const workspace = join(home, "workspace");
const plugin = join(home, "plugin");
const preset = "xlink-antigravity-native";
const token = randomUUID();
const requests = [];
const applied = [];
const models = [{ id: "gemini-fast", name: "Gemini Fast" }, { id: "gemini-pro", name: "Gemini Pro" }];
const thoughts = [{ id: "low", name: "Low" }, { id: "high", name: "High" }, { id: "xhigh", name: "Extra" }];
const modes = [{ id: "default", name: "Default" }, { id: "accept-edits", name: "Accept edits" }, { id: "plan", name: "Plan" }];
const commands = [{ name: "compact", description: "Compact context" }];
const firstCatalog = Promise.withResolvers();
let kernel, cancelled = false;
let otherSession, needsLoginSession;
const roles = [];
const overrides = new Map();
const bridge = createServer(async (req, res) => {
  if (req.headers.authorization !== `Bearer ${token}`) return res.writeHead(403).end();
  const url = new URL(req.url, "http://127.0.0.1");
  if (req.method === "GET" && url.pathname.startsWith("/v1/memory/")) {
    const hit = url.pathname.endsWith("/context") && url.searchParams.get("q")?.includes("/gemini-probe first only")
      && !url.searchParams.get("q").includes("second only");
    return res.writeHead(200, { "content-type": "application/json" })
      .end(JSON.stringify(hit ? { enabled: true, text: "PROBE_MEMORY", generation: 1 } : { enabled: false }));
  }
  if (req.url !== "/v1/acp/native-turn" && req.url !== "/v1/acp-preset-applied") return res.writeHead(403).end();
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const turn = JSON.parse(Buffer.concat(chunks));
  if (req.url === "/v1/acp-preset-applied") {
    applied.push(turn);
    return res.writeHead(200, { "content-type": "application/json" }).end('{"ok":true}');
  }
  if (turn.action.action === "catalog") {
    return res.writeHead(200, { "content-type": "application/json" })
      .end(JSON.stringify({ models: requests.length ? models : [], thoughts }));
  }
  if (turn.action.action === "save_mode") {
    overrides.set(turn.sessionId, turn.action.value);
    return res.writeHead(200, { "content-type": "application/json" }).end('{"ok":true}');
  }
  if (turn.action.action === "prompt" && turn.action.text && !turn.action.text.startsWith("/")) {
    const text = turn.action.text;
    const prefix = /^\[Gemini 上下文 · 项目规则\]\nPROBE_RULE\n\[Gemini 上下文结束\]\n\n(?:\[Gemini 上下文 · 角色\]\n([\s\S]+?)\n\[Gemini 上下文结束\]\n\n)?(\[Gemini 上下文 · 技能\]\n\/gemini-probe\nPROBE_SKILL\n\[Gemini 上下文结束\]\n\n)?(\[Gemini 上下文 · 工作台记忆\]\nPROBE_MEMORY\n\[Gemini 上下文结束\]\n\n)?\[Gemini 上下文 · 时间\]\n[^\n]+\n\[Gemini 上下文结束\]\n\n/u;
    const match = prefix.exec(text);
    assert.ok(match, "桥未收到项目规则和时间分隔块");
    roles.push({ sessionId: turn.sessionId, model: turn.action.model, role: match[1] });
    turn.action.text = text.slice(match[0].length);
    assert.equal(Boolean(match[2]), turn.action.text === "/gemini-probe first only", "仅把本轮引用的技能发送到桥");
    assert.equal(Boolean(match[3]), turn.action.text === "/gemini-probe first only", "仅把本轮新召回的工作台记忆发送到桥");
  }
  requests.push(turn);
  if (turn.action.text === "/gemini-probe first only"
      && requests.filter(({ action }) => action.text === turn.action.text).length === 1) {
    return res.writeHead(409, { "content-type": "application/json" }).end('{"error":"quota"}');
  }
  if (turn.action.action !== "prompt") {
    assert.equal(turn.action.action, "models");
    await firstCatalog.promise;
    const offered = turn.sessionId === otherSession ? [{ id: "gemini-other", name: "Gemini Other" }] : models;
    if (turn.sessionId === needsLoginSession) {
      return res.writeHead(409, { "content-type": "application/json" }).end('{"error":"needs_login"}');
    }
    return res.writeHead(200, { "content-type": "application/json" })
      .end(JSON.stringify({ models: offered, thoughts, modes, commands, modeOverride: overrides.get(turn.sessionId) }));
  }
  res.writeHead(200, { "content-type": "application/x-ndjson" });
  const write = event => res.write(JSON.stringify(event) + String.fromCharCode(10));
  if (turn.sessionId === needsLoginSession) {
    write({ stop: "needs_login" });
    res.end();
    return;
  }
  if (turn.action.text === "empty turn") {
    write({ stop: "end_turn" });
    res.end();
    return;
  }
  if (turn.action.text === "tool only") {
    write({ text: "\n> 工具：读文件\n" });
    write({ stop: "no_text" });
    res.end();
    return;
  }
  write({ text: "原生" });
  if (turn.action.text === "cancel this turn") {
    res.on("close", () => { cancelled = true; });
    return;
  }
  await delay(80);
  write({ text: "回复" });
  write({ stop: "end_turn" });
  res.end();
});

async function until(check, label) {
  for (let i = 0; i < 100; i++) {
    if (await check()) return;
    await delay(75);
  }
  assert.fail(label);
}

/** 会话事件异步落盘；Windows 上 stop 是强杀，不等落盘会丢掉刚完成的回复。 */
async function sessionLogSize(sessionId) {
  const root = join(home, "sessions");
  for (const dir of await readdir(root).catch(() => [])) {
    const folder = join(root, dir, sessionId);
    for (const name of await readdir(folder).catch(() => [])) {
      if (name.startsWith("session.") && name.endsWith(".jsonl.zstd")) {
        return (await stat(join(folder, name))).size;
      }
    }
  }
  return 0;
}

/** 等到会话日志停止增长（1 秒静默），再停内核，避免强杀带走最后一条回复。 */
async function waitForFlush(sessionId, before) {
  let last = before;
  let quiet = 0;
  for (let i = 0; i < 50; i++) {
    const size = await sessionLogSize(sessionId);
    if (size > last) { last = size; quiet = 0; }
    else if (size > 0) quiet++;
    if (quiet >= 5) return;
    await delay(200);
  }
  assert.fail("会话日志未落盘，无法验证重启续聊");
}

try {
  await mkdir(workspace);
  await writeFile(join(workspace, "AGENTS.md"), "PROBE_RULE\n");
  const skillDir = join(workspace, ".dsh/skills/gemini-probe");
  await mkdir(skillDir, { recursive: true });
  await writeFile(join(skillDir, "SKILL.md"), "---\nname: gemini-probe\ndescription: Probe explicit Gemini skills\n---\nPROBE_SKILL\n");
  await mkdir(profile, { recursive: true });
  await cp(new URL("../plugins/antigravity-native/", import.meta.url), plugin, { recursive: true });
  const extraPlugins = ["side-chat-preset", "side-chat", "memory"];
  for (const id of extraPlugins) {
    await cp(new URL(`../plugins/${id}/`, import.meta.url), join(home, id), { recursive: true });
  }
  // 0.2.3-alpha.4 把 appendPluginRecord 迁到 dsh-session-store；树里有就一并
  // 链接，否则 host 在新内核上会加载失败（它不再是 dsh-session 的导出）。
  const pluginPeers = ["dsh-llm", "dsh-session"];
  if (existsSync(join(kernelDir, "node_modules/@deepseek-ai/dsh-session-store"))) {
    pluginPeers.push("dsh-session-store");
  }
  for (const [dir, peers] of [[plugin, pluginPeers], [join(home, "memory"), ["dsh-llm", "dsh-tools"]]]) {
    const peerDir = join(dir, "node_modules/@deepseek-ai");
    await mkdir(peerDir, { recursive: true });
    for (const dependency of peers) {
      await symlink(join(kernelDir, "node_modules/@deepseek-ai", dependency), join(peerDir, dependency), "junction");
    }
  }
  await writeFile(join(profile, "package.json"), JSON.stringify({
    private: true, dsh: { profile: { bundles: ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-web-app"] } },
  }));
  await writeFile(join(profile, "cordis.patch.yml"), [
    "- insert:", `    - id: ${preset}`, `      name: ${JSON.stringify(join(plugin, "host/index.js"))}`,
    "      config:", "        role: PROBE_ROLE", "        recallMemory: true",
    ...extraPlugins.flatMap(id => [
      `    - id: xlink-${id}`, `      name: ${JSON.stringify(join(home, id, "host/index.js"))}`,
    ]), "",
  ].join(String.fromCharCode(10)));
  bridge.listen(0, "127.0.0.1");
  await once(bridge, "listening");
  async function start() {
    kernel = await startKernel({ kernelDir, home, workspace, port: await freePort(),
      bridge: { token, url: `http://127.0.0.1:${bridge.address().port}` },
      extraEnv: { CFFIXED_USER_HOME: home, DSH_PROFILE: "web" },
    });
    return connect(kernel.url, kernel.output);
  }
  let api = await start();
  const fingerprint = createHash("sha256").update("dsh-role-follow-v1").update(Buffer.from([1, 0, 0, 0])).digest("hex");
  await until(() => applied.length === 1, "未收到真实 DSH 的预设加载确认");
  assert.deepEqual(applied[0], { profile: "web", digest: fingerprint });
  const declaration = await api.call("agentPresets/read", { agentPreset: preset });
  assert.match(declaration.content, /@deepseek-ai\/dsh-skill-filesystem/u, "预设查看器读取技能提供器行");
  const { presets } = await api.call("agentPresets/list", {});
  const agentPreset = presets.find(row => row.isDefault)?.id;
  assert.ok(agentPreset, "未找到当前默认 Agent 预设");
  const { content } = await api.call("agentPresets/read", { agentPreset });
  const { parse } = createRequire(join(kernelDir, "node_modules/@deepseek-ai/dsh-config-editor/package.json"))("yaml");
  const rows = parse(content, { customTags: [{ tag: "tag:yaml.org,2002:js", resolve: value => value }] });
  const persona = rows.find(row => row.name === "@deepseek-ai/dsh-persona")?.config?.prefix?.trim();
  assert.ok(persona?.includes("{{model}}"), "探针预设必须包含模型占位符，才能验证替换");
  const { workspace: { workspaceId } } = await api.call("workspace/create", { request: { path: workspace } });
  const { sessionId } = await api.call("session/create", { request: { workspaceId, agentPreset: preset } });
  const skills = await api.call("skills/list", { request: { sessionId } });
  assert.ok(skills.skills.some(({ name }) => name === "gemini-probe"), "工作台的 / 技能菜单可发现预设技能");
  const options = async (payload) => {
    const response = await api.postJson("/api/xlink-antigravity-mode", JSON.stringify({ sessionId, ...payload }));
    assert.equal(response.status, 200, response.text);
    return JSON.parse(response.text);
  };
  // 目录由插件在会话首次出现时自动拉取，不再需要工作台里的加载按钮。
  await until(() => requests.some(entry => entry.action.action === "models"), "会话创建后没有自动拉取模型");
  let returned = false;
  const pendingOptions = options({ action: "modes" }).then((data) => { returned = true; return data; });
  pendingOptions.catch(() => {});
  await delay(100);
  firstCatalog.resolve();
  assert.equal(returned, false, "不能在目录到达前返回空命令列表");
  assert.deepEqual((await pendingOptions).commands, commands);
  let catalog;
  await until(async () => {
    catalog = await api.call("models/catalog", {});
    return catalog.groups.find(group => group.id === preset)?.models.length === models.length;
  }, "自动拉取的模型没有进入原生目录");
  const gemini = catalog.groups.find(group => group.id === preset);
  assert.deepEqual(gemini?.models.map(model => model.id), models.map(model => model.id));
  assert.ok(gemini.models.find(model => model.id === "gemini-pro").reasoning.efforts
    .some(effort => effort.id === "xhigh"), "思考等级没有进入原生模型目录");
  await api.call("session/selectModel", { request: { sessionId, provider: preset, model: "gemini-pro", reasoningEffort: "xhigh" } });
  const send = text => api.call("session/prompt", { request: { sessionId, requestId: randomUUID(), mode: "queue", content: [{ type: "text", text }] } });
  const completed = (count, id = sessionId) => until(async () => {
    const page = await api.call("session/events", { request: { address: { kind: "session", sessionId: id } } });
    const replies = (page.records ?? page.events ?? page.items).map(entry => entry.event ?? entry)
      .filter(event => event.type === "assistant/message");
    return replies.length === count && JSON.stringify(replies.at(-1)).includes("原生回复");
  }, `第 ${count} 条回复未写入 DSH 会话`);
  const persisted = await sessionLogSize(sessionId);
  await send("/gemini-probe first only");
  await until(async () => {
    const page = await api.call("session/events", { request: { address: { kind: "session", sessionId } } });
    return (page.records ?? page.events ?? page.items).some(entry => {
      const event = entry.event ?? entry;
      return event.type === "turn/end" && event.data?.reason?.kind === "error";
    });
  }, "首轮额度不足未正常结束，不能验证记忆重试");
  await send("/gemini-probe first only");
  await completed(1);
  assert.equal((await options({ action: "set", mode: "default" })).mode, "default");
  await waitForFlush(sessionId, persisted);
  await kernel.stop();
  api = await start();
  await until(() => applied.length === 2, "新内核未再次确认实际加载的预设");
  assert.deepEqual(applied[1], applied[0]);
  // 重启先从壳读取模型提示，再按恢复的会话核对 CLI 目录。
  const resumedCatalog = await api.call("models/catalog", {});
  assert.ok(resumedCatalog.groups.some(group => group.id === preset), "重启后模型目录丢失");
  await send("second only");
  await completed(2);
  await send("cancel this turn");
  await until(() => requests.some(({ action }) => action.text === "cancel this turn"), "未收到第三轮");
  await api.call("session/cancel", { request: { sessionId } });
  await until(() => cancelled, "停止没有关闭请求");
  assert.deepEqual(requests.filter(({ action }) => action.action === "models").map(({ resume }) => resume),
    [false, true], "重启后核对原 ACP 会话");
  assert.deepEqual(requests.filter(({ action }) => action.action === "prompt"), [
    { action: "prompt", text: "/gemini-probe first only", model: "gemini-pro", thought: "xhigh", images: [] },
    { action: "prompt", text: "/gemini-probe first only", model: "gemini-pro", thought: "xhigh", images: [] },
    { action: "prompt", text: "second only", model: "gemini-pro", thought: "xhigh", mode: "default", images: [] },
    { action: "prompt", text: "cancel this turn", model: "gemini-pro", thought: "xhigh", mode: "default", images: [] },
  ].map((action, i) => ({ sessionId, cwd: requests[0].cwd, action, resume: i > 1, protocol: 2 })));
  assert.equal(await realpath(requests[0].cwd), await realpath(workspace));
  // 普通会话没有专属预置，靠本轮选中的 Gemini 模型补绑；这条路径不能依赖 agent/created。
  const { sessionId: plain } = await api.call("session/create", { request: { workspaceId } });
  const discovered = await api.postJson("/api/xlink-antigravity-mode", JSON.stringify({ sessionId: plain, action: "discover" }));
  assert.equal(discovered.status, 200, discovered.text);
  assert.deepEqual(JSON.parse(discovered.text).models, models);
  assert.ok(requests.some(({ sessionId, action }) => sessionId === plain && action.action === "models"));
  await api.call("session/selectModel", { request: { sessionId: plain, provider: preset, model: "gemini-pro", reasoningEffort: "xhigh" } });
  await api.call("session/prompt", { request: { sessionId: plain, requestId: randomUUID(), mode: "queue", content: [{ type: "text", text: "plain session" }] } });
  await completed(1, plain);
  assert.deepEqual(requests.find(({ action }) => action.text === "plain session"), {
    sessionId: plain, cwd: requests[0].cwd, resume: false, protocol: 2,
    action: { action: "prompt", text: "plain session", model: "gemini-pro", thought: "xhigh", images: [] },
  });
  // 单像素 RGB PNG 已满足内核的图片规范化要求，桥上应收到原始字节。
  const png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
  await api.call("session/prompt", { request: {
    sessionId: plain, requestId: randomUUID(), mode: "queue",
    content: [{ type: "image", mediaType: "image/png", data: png }],
  } });
  await completed(2, plain);
  assert.deepEqual(requests.find(({ action }) => action.images?.length), {
    sessionId: plain, cwd: requests[0].cwd, resume: true, protocol: 2,
    action: { action: "prompt", text: "", model: "gemini-pro", thought: "xhigh", images: [{ mimeType: "image/png", data: png }] },
  });
  // 只发起工具/编排、没有文本的轮次必须明确报错，不能显示空回复。
  for (const [index, text] of ["empty turn", "tool only"].entries()) {
    const countEnds = async () => {
      const page = await api.call("session/events", { request: { address: { kind: "session", sessionId: plain } } });
      return (page.records ?? page.events ?? page.items).map(entry => entry.event ?? entry)
        .filter(event => event.type === "turn/end");
    };
    const before = (await countEnds()).length;
    await api.call("session/prompt", { request: { sessionId: plain, requestId: randomUUID(), mode: "queue", content: [{ type: "text", text }] } });
    await until(async () => {
      const ends = await countEnds();
      return ends.length > before && ends.at(-1)?.data?.reason?.kind === "error"
        && JSON.stringify(ends.at(-1)).includes("没有返回正文或思考内容");
    }, `无正文轮次没有明确报错：${index}`);
  }
  assert.equal((await options({ action: "set", mode: "plan" })).mode, "plan");
  assert.deepEqual(await options({ action: "run", command: "compact" }), { ok: true });
  await until(() => requests.some(({ action }) => action.text === "/compact" && action.mode === "plan"),
    "命令未按已保存的计划模式到达 Gemini");
  // B 刷新不同工作区的目录，不影响 A 已确认的模型与选中的思考等级。
  const otherWorkspace = join(home, "other-workspace");
  await mkdir(otherWorkspace);
  const { workspace: { workspaceId: otherId } } = await api.call("workspace/create", { request: { path: otherWorkspace } });
  ({ sessionId: otherSession } = await api.call("session/create", { request: { workspaceId: otherId } }));
  const plainOptions = (action, sessionId = plain) =>
    api.postJson("/api/xlink-antigravity-mode", JSON.stringify({ sessionId, action }));
  const otherCatalog = await plainOptions("discover", otherSession);
  assert.equal(otherCatalog.status, 200, otherCatalog.text);
  assert.deepEqual(JSON.parse(otherCatalog.text).models.map(({ id }) => id), ["gemini-other"]);
  const sendPlain = (text) => api.call("session/prompt", { request: {
    sessionId: plain, requestId: randomUUID(), mode: "queue", content: [{ type: "text", text }],
  } });
  await sendPlain("A after B discovery");
  await completed(3, plain);
  const afterB = requests.find(({ action }) => action.text === "A after B discovery");
  assert.equal(afterB?.action.model, "gemini-pro");
  assert.equal(afterB?.action.thought, "xhigh");
  assert.equal(afterB?.sessionId, plain);

  needsLoginSession = plain;
  await sendPlain("expires after send");
  await until(async () => {
    const status = await plainOptions("modes");
    return JSON.parse(status.text).code === "needs_login";
  }, "原会话没有收到登录失效状态");
  const failedRecovery = await plainOptions("recover");
  assert.equal(JSON.parse(failedRecovery.text).code, "needs_login");
  const promptCount = requests.filter(({ action }) => action.action === "prompt").length;
  needsLoginSession = undefined;
  const recovered = await plainOptions("recover");
  assert.equal(recovered.status, 200, recovered.text);
  assert.equal(requests.filter(({ action }) => action.action === "prompt").length, promptCount,
    "仅重检登录，不应自动重放消息");
  await sendPlain("user sends after recovery");
  await completed(4, plain);
  assert.equal(requests.filter(({ action }) => action.text === "expires after send").length, 1);
  assert.equal(requests.filter(({ action }) => action.text === "user sends after recovery").length, 1);

  const side = { parentSessionId: plain, workspaceId, threadId: randomUUID() };
  const savedSide = await api.callSideChat("saveDraft", { ...side, draft: "side mode probe", quotes: [],
    selectedModel: { provider: preset, model: "gemini-pro" } });
  assert.ok(savedSide.ok, JSON.stringify(savedSide));
  const beforeSide = requests.filter(({ action }) => action.action === "prompt").length;
  const preparedSide = await api.callSideChat("getForParent", { ...side, preparePermissions: true });
  assert.ok(preparedSide.ok, JSON.stringify(preparedSide));
  const sideSessionId = preparedSide.value.active.sideSessionId;
  const sideEvents = await api.call("session/events", { request: { address: { kind: "session", sessionId: sideSessionId } } });
  assert.ok((sideEvents.records ?? sideEvents.events ?? sideEvents.items).some(entry => {
    const event = entry.event ?? entry;
    return event.type === "model/selection" && event.data.provider === preset;
  }), "侧聊首问前必须发布模型选择，输入栏才能找到 Gemini 权限入口");
  const sideOptions = async (payload) => {
    const response = await api.postJson("/api/xlink-antigravity-mode", JSON.stringify({ sessionId: sideSessionId, ...payload }));
    assert.equal(response.status, 200, response.text);
    return JSON.parse(response.text);
  };
  assert.deepEqual((await sideOptions({ action: "modes" })).modes, modes);
  const sideMode = await sideOptions({ action: "set", mode: "accept-edits" });
  assert.equal(sideMode.mode, "accept-edits");
  assert.deepEqual(sideMode.commands, []);
  assert.equal(overrides.get(sideSessionId), "accept-edits");
  assert.equal(overrides.get(plain), undefined);
  assert.equal(requests.filter(({ action }) => action.action === "prompt").length, beforeSide);
  assert.ok(roles.some(row => row.sessionId === sessionId), "未收到 Gemini 预设会话的人设");
  for (const row of roles) {
    const expected = row.sessionId === sessionId ? persona.replaceAll("{{model}}", row.model) : undefined;
    assert.equal(row.role, expected, "只有 Gemini 预设会话应带入当前人设，并替换模型名");
    assert.doesNotMatch(row.role ?? "", /PROBE_ROLE/u, "不再注入旧版手填角色");
  }
  console.log("通过：预设组合和技能菜单、显式技能和当轮记忆、失败重试与不重放旧前缀、原生选模和命令、重启续聊、取消、纯图片、无正文报错、跨会话选模、登录恢复、侧聊独立权限。");
} finally {
  firstCatalog.resolve();
  await kernel?.stop();
  bridge.closeAllConnections();
  if (bridge.listening) bridge.close();
  await rm(home, { recursive: true });
}
