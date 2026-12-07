import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { setImmediate } from "node:timers/promises";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../client/client.js", import.meta.url), "utf8");
const preset = "xlink-antigravity-native";
const permission = "conversation.input.permission";

function sendBlocks() {
  let current;
  const listeners = new Set();
  return {
    storeFor: () => ({
      getSnapshot: () => current,
      subscribe(listener) { listeners.add(listener); return () => listeners.delete(listener); },
    }),
    set(_id, value) { current = value; for (const listener of listeners) listener(); },
  };
}

function hooks({ bindRef } = {}) {
  let current;
  const react = {
    createElement: (type, props, ...children) => {
      const node = { type, props, children };
      if (props?.ref && bindRef) bindRef(node);
      return node;
    },
    useSyncExternalStore: (_subscribe, getSnapshot) => getSnapshot(),
    useId: () => ":r1:",
    useRef: (initial) => react.useState({ current: initial })[0],
    useEffect: (callback, deps) => {
      const index = current.effectIndex++;
      const previous = current.effects[index];
      if (previous?.deps.every((dep, i) => Object.is(dep, deps[i]))) return;
      current.effects[index] = { deps, callback, cleanup: previous?.cleanup };
    },
    useState(initial) {
      const view = current;
      const i = view.hook++;
      if (i >= view.states.length) view.states[i] = initial;
      return [view.states[i], (value) => {
        view.states[i] = typeof value === "function" ? value(view.states[i]) : value;
      }];
    },
  };
  return {
    react,
    mount(entry) {
      const view = { states: [], effects: [] };
      return {
        render() {
          current = view;
          view.hook = 0;
          view.effectIndex = 0;
          const result = entry();
          for (const effect of view.effects) {
            if (!effect.callback) continue;
            effect.cleanup?.();
            effect.cleanup = effect.callback();
            effect.callback = undefined;
          }
          return result;
        },
        close() { for (const effect of view.effects) effect.cleanup?.(); },
      };
    },
  };
}

function client({ react, conversation, fetch, invoke, modelDirectories, navigator, nativePermission, nativeStats, sessions, uiConversation,
  translate = () => (key) => key, dismissOutside = () => {}, timers = {} }) {
  const slots = new Map();
  const permissionEntries = [];
  runInNewContext(source, {
    window: {
      __TAURI_INTERNALS__: invoke && { invoke },
      __ModuleLoader__: { load: ({ factory }) => factory((id) => id === "react" ? react
        : { Button: "button", DisclosureRow: "disclosure", Tooltip: "tooltip", useDismissOnOutsidePointer: dismissOutside,
          RiskConfirmation: function RiskConfirmation() {} }).apply({
        conversation, modelDirectories, sessions, uiConversation, locale: { bind: translate },
        effect: (callback) => callback(),
        slots: {
          inject: (_name, cb) => cb(),
          register: ({ name, id, key, priority }, render) => {
            if (name === permission) {
              permissionEntries.push({ options: { id, priority }, component: render });
              slots.set(name, render);
            } else slots.set(id || key ? name + ":" + (id || key) : name, render);
          },
          entries: nativePermission || nativeStats
            ? (name) => name === permission ? permissionEntries : (nativeStats ?? [])
            : undefined,
          subscribe: () => () => {},
        },
      }) },
    },
    AbortController, EventTarget, Event, CustomEvent, TextEncoder, fetch, navigator, setTimeout, clearTimeout, ...timers,
  });
  if (nativePermission) permissionEntries.push(nativePermission);
  return slots;
}

const props = {
  sessionId: "session",
  locked: false,
  useProjection: (_key, select) => select({ next: { provider: preset } }),
  useSession: (select) => select({ running: false, pendingSubmissions: [] }),
};
const nativePermission = { component: "native-permission", options: { priority: 0 },
  inject: (sessionId) => ({ select: () => sessionId, hooks: { permissionCatalog: {} } }) };
const children = (view, type) => view.children.flat().filter((node) => node?.type === type);
const button = (view, title) => children(view, "button").find((node) => node.children[0] === title);
const component = (view, name) => view.children.find((node) => node?.type?.name === name);

const statsLocale = () => (key, args) => ({
  "number.thousand": "{value}K", "number.million": "{value}M", "number.billion": "{value}B",
  "message.tokensPerSecond": "{tps} tok/s", "message.turnUsage.count": "{count} tok",
  "message.turnUsage.reasoning": "（含推理 {tokens}）",
  "message.turnUsage.cacheHit": "缓存命中", "message.turnUsage.input": "未缓存输入",
  "message.turnUsage.cacheRead": "缓存读取", "message.turnUsage.cacheWrite": "缓存写入",
  "message.turnUsage.output": "输出",
  "stats.cacheHit": "缓存命中 {percent}%", "stats.counts": "{turns} 轮 {steps} 步",
  "stats.dialog.title": "会话统计", "stats.dialog.usageTitle": "Token 用量",
  "stats.dialog.llmTime": "模型用时", "stats.dialog.toolTime": "工具调用用时",
  "stats.dialog.ttft": "首 token 平均（TTFT）", "stats.dialog.speed": "输出速度（TPS）",
  "duration.compactSeconds": "{seconds}秒", "duration.compactMinutes": "{minutes}分{seconds}秒",
  "context.aria": "上下文已用 {percent}", "context.used": "上下文已用",
}[key] ?? key).replace(/\{(\w+)\}/g, (_template, name) => args?.[name]);

const sample = { model: "neon", used: 116380, contextWindow: 1048576, inputTokens: 2881, outputTokens: 38, cacheReadTokens: 8719 };
const baseTotals = { inputTokens: 2881, outputTokens: 38, cacheReadTokens: 8719, cacheWriteTokens: 0 };
const telemetry = { last: sample, decodeMs: 4000, decodeTokens: 38, totals: baseTotals };
const selection = { next: { provider: preset, model: "neon" } };
const statPortal = "portal";
const defaultSessionStats = {
  turns: 1, steps: 1, llmMs: 0, toolMs: 0, ttftMs: 0, ttftSteps: 0, decodeMs: 0, decodeTokens: 0,
};

function statsContext({ state = telemetry, modelSelection = selection, sessionStats = defaultSessionStats, useChat, contextPressure, performanceUsage, ...options } = {}) {
  const { react } = hooks();
  const slots = client({ react, conversation: {}, translate: statsLocale, ...options });
  const entryProps = {
    sessionId: "session", useDocumentPortal: () => statPortal,
    useProjection: (key, select) => select({
      modelSelection, antigravityUsage: state, sessionStats, contextPressure,
    }[key]),
    useChat: useChat ?? (() => undefined),
    ...(performanceUsage === undefined ? {} : { usePerformanceUsage: performanceUsage }),
  };
  const render = (id) => {
    const item = slots.get("conversation.composer.dock:" + id)?.(entryProps);
    return item ? item.type(item.props) : null;
  };
  return {
    activity: render("activity"), usage: render("usage"), context: render(preset + "-context"),
    slots, entryProps,
  };
}

function statistics(options) {
  return statsContext(options).activity;
}

const sectionOf = (pill, key) => pill.props.sections.find((section) => section.key === key);
const rowsOf = (pill, key) => sectionOf(pill, key).rows;
const finding = (pill, section, key) => rowsOf(pill, section).find(([row]) => row === key)?.[2];

test("底部统计拆成 activity、usage、context 三个入口，详情按 DSH 分区", () => {
  const { activity, usage, context } = statsContext();
  assert.equal(activity.props.kind, "activity");
  assert.equal(activity.props.accessible, "1 轮 1 步 · 9.5 tok/s");
  const stats = sectionOf(activity, "stats");
  assert.equal(stats.title, "会话统计");
  assert.equal(stats.value, "1 轮 1 步");
  assert.equal(stats.rows.map(([key]) => key).join(","), "speed");
  assert.equal(finding(activity, "stats", "speed"), "9.5 tok/s");

  assert.equal(usage.props.kind, "usage");
  assert.equal(usage.props.accessible, "11.6K tok · 缓存命中 75%");
  const tokens = sectionOf(usage, "usage");
  assert.equal(tokens.title, "Token 用量");
  assert.equal(tokens.value, "11.6K tok");
  assert.equal(tokens.rows.map(([key]) => key).join(","), "cacheHit,input,cacheRead,output");
  assert.equal(finding(usage, "usage", "cacheHit"), "75.2%");
  assert.equal(finding(usage, "usage", "input"), "2.9K tok");
  assert.equal(finding(usage, "usage", "cacheRead"), "8.7K tok");
  assert.equal(finding(usage, "usage", "output"), "38 tok");

  assert.equal(context.props.kind, "context");
  assert.equal(context.props.accessible, "上下文已用 11%");
  assert.equal(context.props.label, "11%");
  assert.equal(context.props.sections[0].value, "11% · 116K / 1.0M");
});

test("三个统计槽位互相独立，非 Gemini 交还原生统计", () => {
  const { slots } = statsContext();
  const dockKeys = [...slots.keys()].filter((key) => key.startsWith("conversation.composer.dock:")).sort();
  assert.deepEqual(dockKeys, [
    "conversation.composer.dock:activity",
    "conversation.composer.dock:usage",
    "conversation.composer.dock:" + preset + "-context",
  ]);

  const nativeActivity = "native-activity";
  const nativeUsage = "native-usage";
  const nativeStats = [
    { component: nativeActivity, options: { id: "activity" }, inject: () => ({}) },
    { component: nativeUsage, options: { id: "usage" }, inject: () => ({}) },
  ];
  const fallback = statsContext({ nativeStats, modelSelection: { next: { provider: "deepseek", model: "other" } } });
  assert.equal(fallback.activity.type, nativeActivity);
  assert.equal(fallback.usage.type, nativeUsage);
  assert.equal(fallback.context, null);
});

test("没有 ACP 样本时 activity 仍显示轮次，usage 与 context 隐藏", () => {
  const empty = statsContext({ state: { last: null, decodeMs: 0, decodeTokens: 0, totals: {} } });
  assert.equal(empty.activity.props.accessible, "1 轮 1 步");
  assert.equal(empty.usage, null);
  assert.equal(empty.context, null);

  const switched = statsContext({ modelSelection: { next: { provider: preset, model: "carbon" } } });
  assert.match(switched.activity.props.accessible, /1 轮 1 步 · 9\.5 tok\/s/u);
  assert.match(switched.usage.props.accessible, /11\.6K tok/u);
  assert.equal(switched.context.props.label, "11%");
});

test("紧凑模式只留速度与缓存命中，且不出弹层", () => {
  const compact = statsContext({ performanceUsage: () => "compact" });
  assert.equal(compact.activity.props.accessible, "9.5 tok/s");
  assert.equal(compact.activity.props.interactive, false);
  assert.equal(compact.activity.props.sections, undefined);
  assert.equal(compact.usage.props.accessible, "缓存命中 75%");
  assert.equal(compact.usage.props.interactive, false);
  assert.equal(compact.context.props.kind, "context");

  const empty = statsContext({ performanceUsage: () => "compact", state: { last: null, decodeMs: 0, decodeTokens: 0, totals: {} } });
  assert.equal(empty.activity, null);
  assert.equal(empty.usage, null);
});

test("sessionStats 缺席时用窗口节点回退轮次与步数", () => {
  const pill = statistics({
    sessionStats: null,
    useChat: (select) => select({ legacy: { nodes: [
      { kind: "assistant", turn: 1 }, { kind: "assistant", turn: 1 }, { kind: "assistant", turn: 2 },
    ] } }),
  });
  assert.match(pill.props.accessible, /^2 轮 3 步/u);
});

test("缓存按精确比例四舍五入，部分命中不会显示 100，缺失桶不显示", () => {
  const usage = (inputTokens, cacheReadTokens, cacheWriteTokens) => statsContext({
    state: { ...telemetry, totals: { inputTokens, outputTokens: 38, cacheReadTokens, cacheWriteTokens } },
  }).usage;
  assert.match(finding(usage(1, 199, 0), "usage", "cacheHit"), /^99\.5%$/u);
  assert.match(finding(usage(1, 1999, 0), "usage", "cacheHit"), /^99\.95%$/u);
  assert.match(finding(usage(1, 9_007_199_254_740_000, 0), "usage", "cacheHit"), /^99\.99999+%$/u);
  assert.match(finding(usage(0, 100, 0), "usage", "cacheHit"), /^100%$/u);
  assert.match(finding(usage(0, 100, 100), "usage", "cacheHit"), /^50%$/u);
  assert.match(finding(usage(99, 0, 0), "usage", "cacheHit"), /^0%$/u);
  const missing = usage(99, undefined, 3);
  assert.doesNotMatch(missing.props.accessible, /缓存命中/u);
  assert.equal(rowsOf(missing, "usage").some(([key]) => ["cacheRead", "cacheHit"].includes(key)), false);
  assert.equal(finding(missing, "usage", "output"), "38 tok");
});

test("用量详情沿用 DSH 结构，token 读数统一走 K/M/B 缩写", () => {
  const withTotals = (totals) => statsContext({ state: { ...telemetry, totals } }).usage;
  assert.equal(finding(withTotals({ inputTokens: 0, outputTokens: 1 }), "usage", "input"), "0 tok");
  assert.equal(finding(withTotals({ inputTokens: 999, outputTokens: 0 }), "usage", "input"), "999 tok");
  assert.equal(finding(withTotals({ inputTokens: 1_029, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 0 }), "usage", "input"), "1.0K tok");
  assert.equal(finding(withTotals({ inputTokens: 23_284, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 0 }), "usage", "input"), "23.3K tok");
  assert.equal(finding(withTotals({ inputTokens: 2_250_000, outputTokens: 0 }), "usage", "input"), "2.3M tok");
  assert.equal(finding(withTotals({ inputTokens: 1_250_000_000, outputTokens: 0 }), "usage", "input"), "1.3B tok");
  assert.equal(finding(withTotals({ inputTokens: 1, outputTokens: 1_029, reasoningTokens: 500 }), "usage", "output"), "1.0K tok（含推理 500）");
  const pill = withTotals({ inputTokens: 23_284, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 0 });
  assert.equal(sectionOf(pill, "usage").value, "23.3K tok");
  assert.match(pill.props.accessible, /23\.3K tok · 缓存命中 0%/u);
});

test("混合会话已有内核上下文计量时不再重复显示 ACP 上下文入口", () => {
  const pressure = { contextWindow: 1048576, pressureTokens: 11638 };
  assert.equal(statsContext({ contextPressure: pressure }).context, null);
  assert.equal(statsContext().context.props.kind, "context");
});

test("详情通过 portal 打开，静态行可读，点击外部和 Escape 关闭", () => {
  const { react, mount } = hooks();
  const events = new Map();
  const ownerDocument = {
    addEventListener: (type, handler) => events.set(type, handler),
    removeEventListener: (type) => events.delete(type),
  };
  let focused = false, pointerDismiss;
  const slots = client({ react, conversation: {}, translate: statsLocale,
    dismissOutside: (_root, open, setOpen) => { pointerDismiss = open ? () => setOpen(false) : undefined; } });
  const kind = slots.get("conversation.composer.dock:activity")({
    sessionId: "session", useDocumentPortal: () => statPortal,
    useProjection: (key, select) => select({ modelSelection: selection, antigravityUsage: telemetry,
      sessionStats: defaultSessionStats }[key]),
    useChat: () => undefined,
  });
  const pill = kind.type(kind.props);
  const mounted = mount(() => pill.type(pill.props));
  const trigger = (view) => view.children[0].children[0];
  let view = mounted.render();
  view.props.ref.current = { ownerDocument, closest: () => null, contains: (target) => target === "trigger" };
  trigger(view).props.ref.current = { focus() { focused = true; } };
  assert.equal(trigger(view).props["data-antigravity-stats"], "activity");
  assert.equal(trigger(view).props["aria-haspopup"], "dialog");
  assert.equal(trigger(view).props["aria-expanded"], false);
  trigger(view).props.onClick();
  view = mounted.render();
  assert.equal(trigger(view).props["aria-expanded"], true);
  const portal = view.children[1];
  assert.equal(portal.type, statPortal);
  const dialog = portal.children[0];
  assert.equal(dialog.props.role, "dialog");
  assert.equal(dialog.props["data-antigravity-stats-detail"], "activity");
  assert.equal(trigger(view).props["aria-controls"], dialog.props.id);
  dialog.props.ref.current = { contains: (target) => target === "detail", focus() {} };
  assert.equal(dialog.children.length, 1);
  const statsSection = dialog.children[0].children[0];
  assert.deepEqual(statsSection.children[2].children.slice(0, 2).map(({ type }) => type), ["dt", "dd"]);
  events.get("click")({ target: "detail" });
  assert.equal(trigger(mounted.render()).props["aria-expanded"], true);
  portal.props.onKeyDownCapture({ key: "Escape", stopPropagation() {}, preventDefault() {} });
  assert.equal(trigger(mounted.render()).props["aria-expanded"], false);
  assert.equal(focused, true);

  trigger(mounted.render()).props.onClick();
  mounted.render();
  pointerDismiss();
  assert.equal(trigger(mounted.render()).props["aria-expanded"], false);

  trigger(mounted.render()).props.onClick();
  mounted.render();
  events.get("click")({ target: "outside" });
  assert.equal(trigger(mounted.render()).props["aria-expanded"], false);
  assert.equal(events.has("click"), false);
});

test("用量浮层以触发按钮为锚：贴合 8px，左缘优先，窄窗改右缘并随缩放更新", () => {
  const listeners = new Map();
  const doc = {
    defaultView: {
      innerWidth: 830, innerHeight: 700,
      addEventListener: (type, handler) => listeners.set(type, handler),
      removeEventListener: (type) => listeners.delete(type),
    },
    addEventListener: (type, handler) => listeners.set("doc:" + type, handler),
    removeEventListener: (type) => listeners.delete("doc:" + type),
  };
  let rect = { left: 120, right: 420, top: 600, bottom: 620 };
  const trigger = { ownerDocument: doc, getBoundingClientRect: () => rect, focus() {} };
  const panel = { ownerDocument: doc, style: {}, contains: () => false, focus() {} };
  const root = { ownerDocument: doc, closest: () => null, contains: () => false };
  const { react, mount } = hooks({ bindRef(node) {
    if (node.props["data-antigravity-stats"]) node.props.ref.current = trigger;
    else if (node.props["data-antigravity-stats-detail"]) node.props.ref.current = panel;
    else if (node.props.ref && node.props.className === "xlink-antigravity-stats") node.props.ref.current = root;
  } });
  const slots = client({ react, conversation: {}, translate: statsLocale });
  const kind = slots.get("conversation.composer.dock:activity")({
    sessionId: "session", useDocumentPortal: () => statPortal,
    useProjection: (key, select) => select({ modelSelection: selection, antigravityUsage: telemetry,
      sessionStats: defaultSessionStats }[key]),
    useChat: () => undefined,
  });
  const pill = kind.type(kind.props);
  const mounted = mount(() => pill.type(pill.props));
  let view = mounted.render();
  view.children[0].children[0].props.onClick();
  view = mounted.render();
  assert.equal(panel.style.left, "120px");
  assert.equal(panel.style.bottom, "108px");
  assert.equal(panel.style.maxHeight, "580px");
  assert.equal(panel.style.width, "440px");
  assert.equal(panel.style.visibility, "visible");

  rect = { left: 700, right: 800, top: 600, bottom: 620 };
  listeners.get("resize")();
  assert.equal(panel.style.left, "360px");

  doc.defaultView.innerWidth = 400;
  rect = { left: 150, right: 350, top: 600, bottom: 620 };
  listeners.get("resize")();
  assert.equal(panel.style.width, "376px");
  assert.equal(panel.style.left, "12px");

  doc.defaultView.innerWidth = 300;
  rect = { left: 100, right: 200, top: 600, bottom: 620 };
  listeners.get("resize")();
  assert.equal(panel.style.width, "276px");
  assert.equal(panel.style.left, "12px");
  mounted.close();
  assert.equal(listeners.has("resize"), false);
});

test("切到 Gemini 的普通历史会话显示发送范围，空会话和侧聊不显示", () => {
  const react = hooks();
  const slots = client({
    react: react.react, conversation: {},
    sessions: { list: { subscribe: () => () => {}, getSnapshot: () => ({ byId: { side: { origin: "side" } } }) } },
  });
  const render = slots.get("conversation.input.dock:" + preset + "-history-switch");
  const gemini = { provider: preset };
  const dsh = { provider: "deepseek" };
  const hint = (sessionId, next, lastUsed) => render({ sessionId, useProjection: (_, select) => select({ next, lastUsed }) });
  assert.deepEqual(hint("history", gemini, dsh).children, ["本轮发送当前消息，可引用前文"]);
  assert.equal(hint("history", gemini, null), false);
  assert.equal(hint("history", gemini, gemini), false);
  assert.equal(hint("history", dsh, gemini), false);
  assert.equal(hint("side", gemini, dsh), false);
});
const catalog = (mode = "auto") => Response.json({
  modes: [{ id: "auto" }, { id: "accept-edits" }], mode, commands: [{ name: "compact" }],
});
const failure = (code, confirmation) => Response.json({ error: code, code, confirmation }, { status: 409 });

test("Gemini 预设使用单一权限菜单，完全访问须勾选风险确认", async () => {
  const { react, mount } = hooks();
  const blocks = sendBlocks();
  const decisions = [];
  let fullAccess = false;
  const slots = client({
    react, conversation: { blocks }, nativePermission,
    fetch: async (_url, { body }) => JSON.parse(body).action === "set"
      ? failure("confirmation_required", { kind: "full_access", id: "risk" })
      : Response.json({ modes: [{ id: "default" }, { id: "accept-edits" }, { id: "auto" }, { id: "plan" }],
        currentMode: "default", mode: fullAccess ? "full-access" : "" }),
    invoke: async (command, args) => {
      assert.equal(command, "acp_workbench_confirmation");
      assert.equal(args.requestId, "risk");
      decisions.push(args.decision);
      fullAccess = args.decision === "full_access";
      return { ok: true };
    },
  });
  const permissionSlot = slots.get(permission);
  const render = (currentValue) => permissionSlot({
    ...props,
    useProjection: (key, pick) => pick({
      agentPreset: preset, modelSelection: { next: { provider: preset } }, permissions: { currentValue },
    }[key]),
  });
  const mode = render("workspace-write");
  assert.equal(mode.type.name, "ModeSelect");
  assert.equal(render("read-only").type, "native-permission");
  const view = mount(() => mode.type(mode.props));
  view.render();
  await setImmediate();
  const menu = () => component(view.render(), "ToolbarMenu");
  assert.equal(Array.from(menu().props.items, ({ label }) => label).join("/"), "请求批准/接受编辑/自动审查/计划/完全访问");
  const risk = () => component(view.render(), "RiskConfirmation");
  await menu().props.onSelect("full-access");
  assert.equal(risk().props.acknowledged, false);
  risk().props.onConfirm();
  assert.equal(decisions.length, 0);
  risk().props.onCancel();
  await setImmediate();
  assert.equal(menu().props.selectedId, "default");
  await menu().props.onSelect("full-access");
  risk().props.onAcknowledgedChange(true);
  risk().props.onConfirm();
  await setImmediate();
  assert.deepEqual(decisions, ["cancel", "full_access"]);
  assert.equal(menu().props.selectedId, "full-access");
  assert.equal(blocks.storeFor(props.sessionId).getSnapshot(), undefined);
  view.close();
});

test("计划只在 ACP 模式目录提供时可选，用现有流程保存并遵守忙碌状态", async () => {
  for (const supportsPlan of [false, true]) {
    const { react, mount } = hooks();
    const saved = [];
    let running = false;
    const modes = supportsPlan ? [{ id: "default" }, { id: "plan" }] : [{ id: "default" }];
    const slots = client({
      react, conversation: { blocks: sendBlocks() },
      fetch: async (_url, { body }) => {
        const request = JSON.parse(body);
        if (request.action === "set") saved.push(request.mode);
        return Response.json({ modes, currentMode: "default", mode: saved.at(-1) ?? (supportsPlan ? "" : "plan") });
      },
    });
    const entry = slots.get("conversation.input.right:" + preset)({
      ...props, useSession: (select) => select({ running, pendingSubmissions: [] }),
    });
    const picker = entry.type(entry.props);
    const view = mount(() => picker.type(picker.props));
    view.render();
    await setImmediate();
    const menu = () => component(view.render(), "ToolbarMenu").props;
    assert.equal(menu().items.some(({ id }) => id === "plan"), supportsPlan);
    assert.equal(menu().selectedId, "default");
    if (supportsPlan) {
      await menu().onSelect("plan");
      assert.deepEqual(saved, ["plan"]);
      assert.equal(menu().selectedId, "plan");
      assert.equal(menu().label, "计划");
      running = true;
      assert.equal(menu().disabled, true);
    }
    view.close();
  }
});

test("工具轮后权限刷新被中止，保留可用目录并解除发送锁", async () => {
  const { react, mount } = hooks();
  const blocks = sendBlocks();
  const snapshot = blocks.storeFor(props.sessionId).getSnapshot;
  const interrupted = Promise.withResolvers();
  const saved = [];
  let running = false, reads = 0;
  const slots = client({ react, conversation: { blocks }, fetch: async (_url, { body }) => {
    const request = JSON.parse(body);
    if (request.action === "set") {
      saved.push(request.mode);
      return catalog(request.mode);
    }
    if (++reads === 1) return catalog("full-access");
    if (reads === 3) return failure("stopping");
    return { ok: true, json: () => interrupted.promise };
  } });
  const entry = slots.get("conversation.input.right:" + preset)({ ...props,
    useSession: (select) => select({ running, pendingSubmissions: [] }),
  });
  const picker = entry.type(entry.props);
  const view = mount(() => picker.type({ ...picker.props, locked: Boolean(snapshot()) }));
  const menu = () => component(view.render(), "ToolbarMenu")?.props;
  view.render();
  await setImmediate();
  assert.equal(menu().disabled, false);
  running = true;
  assert.equal(menu().disabled, true);
  running = false;
  view.render();
  await setImmediate();
  assert.ok(snapshot());
  interrupted.reject(Object.assign(new Error("Body read aborted"), { name: "AbortError" }));
  await setImmediate();
  assert.equal(menu()?.selectedId, "full-access");
  assert.equal(menu()?.disabled, false);
  assert.equal(snapshot(), undefined);
  running = true;
  view.render();
  running = false;
  view.render();
  await setImmediate();
  assert.equal(menu().disabled, false);
  assert.equal(snapshot(), undefined);
  assert.ok(button(view.render(), "重试连接"));
  await menu().onSelect("accept-edits");
  await menu().onSelect("auto");
  assert.deepEqual(saved, ["accept-edits", "auto"]);
  assert.equal(menu().selectedId, "auto");
  assert.equal(menu().disabled, false);
  view.close();
});

test("ACP 工具记录从开始到完成使用同一聊天节点，详情默认折叠", () => {
  let definition;
  const slots = client({
    react: hooks().react, conversation: {},
    uiConversation: { events: { register: (entry) => { definition = entry; } } },
  });
  const event = { type: "plugin:antigravity/tool", seq: 17,
    data: { version: 1, phase: "start", callId: "call", title: "读文件", status: "in_progress" } };
  const location = { kind: "turn", turn: { turn: 1 } };
  const start = { event, location };
  const match = definition.match(event);
  assert.equal(match.id, "call");
  assert.equal(match.role, "start");
  assert.equal(definition.match({ ...event, type: "tool/call" }), null);
  const state = definition.start({}, start);
  const updated = definition.update({ state }, { event: {
    ...event, data: { phase: "update", status: "completed", result: { text: "已读取" } },
  } });
  const node = definition.buildViewNode({ state: updated, start, key: "tool:call", id: "call" });
  assert.equal(node.anchorSeq, 17);
  assert.equal(node.key, "tool:call");
  assert.equal(node.groupTree, "turn");
  const view = slots.get("conversation.chat.node:antigravity-tool")({ node, useDisclosure: () => ({ expanded: false }) });
  assert.equal(view.props.title, "读文件");
  assert.equal(view.props.open, false);
  assert.equal(view.props.expandable, true);
  assert.equal(view.props.collapsedContent.children[0], "已完成");
});

test("Gemini 预设冷目录只有 DSH 模型时仍提供 Gemini 加载入口", () => {
  const { react, mount } = hooks();
  const model = { id: "same-model" };
  const dshGroups = [{ id: "deepseek", models: [model] }];
  let value = { status: "ready", groups: dshGroups };
  let activePreset = preset;
  const directory = { load() {}, store: { subscribe() {}, getSnapshot: () => value } };
  const slots = client({
    react, conversation: { blocks: sendBlocks() }, modelDirectories: { directoryFor: () => directory },
  });
  const slot = slots.get("conversation.input.left:" + preset);
  const view = mount(() => {
    const entry = slot({ ...props, useProjection: (_key, pick) => pick(activePreset) });
    return entry.type(entry.props);
  });
  const setup = view.render();
  assert.equal(setup.props.needed, true);
  const menu = mount(() => setup.type(setup.props));
  assert.deepEqual(menu.render().children, ["加载 Gemini 模型"]);
  value = { status: "ready", groups: [...dshGroups, { id: preset, models: [{ id: "gemini" }] }] };
  assert.equal(view.render().props.needed, false);
  value = { status: "ready", groups: dshGroups };
  activePreset = "standard";
  assert.equal(view.render().props.needed, false);
  view.close();
});

test("模型菜单只在当前会话目录没有 Gemini 模型时提供加载入口", () => {
  const { react, mount } = hooks();
  const opened = [];
  const lookups = [];
  let loads = 0;
  let value = { status: "ready", groups: [{ id: "deepseek", models: [{ id: "local" }] }] };
  const directory = { load() { loads++; }, store: { subscribe() {}, getSnapshot: () => value } };
  const slots = client({
    react, conversation: {},
    modelDirectories: { directoryFor: (sessionId) => { lookups.push(sessionId); return directory; } },
  });
  const slot = slots.get("conversation.input.model.options:" + preset);
  const view = mount(() => slot({ sessionId: "menu", locked: true, openPane: (pane) => opened.push(pane) }));
  const entry = view.render();
  assert.deepEqual(entry.children, ["加载 Gemini 模型"]);
  assert.equal(entry.props.disabled, true);
  entry.props.onClick();
  assert.equal(opened.length, 1);
  assert.equal(opened[0].key, preset);
  assert.equal(opened[0].title, "Gemini · Antigravity");
  assert.deepEqual(lookups, ["menu"]);
  assert.equal(loads, 1);
  value = { status: "ready", groups: [...value.groups, { id: preset, models: [{ id: "gemini-3-pro" }] }] };
  assert.equal(view.render(), null);
  value = { status: "ready", groups: [{ id: preset, models: [] }] };
  assert.deepEqual(view.render().children, ["加载 Gemini 模型"]);
  view.close();
});

for (const [label, activePreset] of [["普通", "standard"], ["Gemini 预设", preset]]) {
  test(`${label}会话冷目录在输入栏挂载时自动发现，无需点加载菜单`, async () => {
    const { react, mount } = hooks();
    const requests = [];
    let facts = { status: "ready", groups: [{ id: "deepseek", models: [{ id: "local" }] }] };
    const directory = { load() {}, store: { subscribe() {}, getSnapshot: () => facts } };
    const slots = client({
      react, conversation: {}, modelDirectories: { directoryFor: () => directory },
      fetch: async (_url, init) => {
        requests.push(JSON.parse(init.body));
        return failure("confirmation_required", { kind: "project", id: "approval" });
      },
    });
    const slot = slots.get("conversation.input.left:" + preset);
    let sessionId = "regular";
    const view = mount(() => {
      const entry = slot({ sessionId, useProjection: (_, pick) => pick(activePreset) });
      return entry.type(entry.props);
    });
    assert.equal(view.render().props.needed, activePreset === preset);
    assert.deepEqual(requests, [{ sessionId, action: "discover", automatic: true }]);
    await setImmediate();
    const fallback = view.render();
    const pane = mount(() => fallback.type(fallback.props));
    const control = pane.render();
    if (activePreset === preset) assert.deepEqual(control.children, ["加载 Gemini 模型"]);
    else assert.equal(control, null);
    facts = { ...facts, groups: [...facts.groups, { id: preset, models: [{ id: "claude" }] }] };
    sessionId = "another";
    assert.equal(view.render().props.needed, false);
    assert.equal(requests.length, 1);
    view.close();
  });
}

test("Gemini 停止收尾超时后可重试连接，成功后解除发送禁用", async () => {
  const { react, mount } = hooks();
  const blocks = sendBlocks();
  const snapshot = blocks.storeFor(props.sessionId).getSnapshot;
  const actions = [];
  const retried = Promise.withResolvers();
  const error = "正在停止上一轮 Gemini 请求，请稍候。";
  const slots = client({
    react, conversation: { blocks },
    fetch: async (_url, { body }) => {
      actions.push(JSON.parse(body).action);
      return actions.length === 1 ? Response.json({ error, code: "stopping" }, { status: 409 }) : retried.promise;
    },
  });
  const entry = slots.get("conversation.input.right:" + preset)(props);
  const picker = entry.type(entry.props);
  const mode = mount(() => picker.type({ ...picker.props, locked: Boolean(snapshot()) }));
  mode.render();
  await setImmediate();
  const stopping = mode.render();
  assert.equal(stopping.children.find((node) => node?.props?.role === "alert")?.children[0], error);
  assert.ok(snapshot());
  button(stopping, "重试连接").props.onClick();
  mode.render();
  await setImmediate();
  assert.deepEqual(actions, ["modes", "modes"]);
  assert.ok(snapshot());
  retried.resolve(catalog());
  await setImmediate();
  const ready = mode.render();
  assert.equal(snapshot(), undefined);
  assert.equal(component(ready, "ToolbarMenu").props.disabled, false);
  assert.ok(!button(ready, "重试连接"));
  mode.close();
});

test("生产权限槽保留原控件回退，草稿超限也能保存模式且各自解除发送锁", async () => {
  const { react, mount } = hooks();
  const blocks = sendBlocks();
  const snapshot = blocks.storeFor(props.sessionId).getSnapshot;
  let result, reads = 0, loaded = "auto";
  const attachmentIds = [1, 2, 3, 4, 5];
  const slots = client({
    react, nativePermission,
    conversation: {
      blocks, resolveDraftAttachments: () => [], serializeDraftAttachments: async () => ({ attachments: [] }),
    },
    fetch: async (_url, { body }) => {
      if (JSON.parse(body).action === "modes") { reads++; return catalog(loaded); }
      result = Promise.withResolvers();
      return result.promise;
    },
  });
  const permissionSlot = slots.get(permission);
  assert.equal(permissionSlot({ ...props, sessionId: undefined }).type, "native-permission");
  assert.equal(permissionSlot({ ...props, useProjection: (_key, pick) => pick({ next: { provider: "deepseek" } }) }).type, "native-permission");
  const readOnly = permissionSlot({ ...props, useProjection: (key, pick) => pick(key === "permissions"
    ? { currentValue: "read-only" } : { next: { provider: preset } }) });
  assert.equal(readOnly.type, "native-permission");
  assert.equal(readOnly.props.select(), props.sessionId);
  const draft = slots.get("conversation.input.dock:" + preset + "-draft-limits")({
    ...props, useInput: (pick) => pick({ draft: "", attachmentIds }),
  });
  const draftView = mount(() => draft.type(draft.props));
  assert.match(draftView.render().children[0], /4 张图片/);
  const draftBlock = snapshot();
  const renderMode = () => {
    const entry = permissionSlot({ ...props, locked: Boolean(snapshot()) });
    return entry.type(entry.props);
  };
  const mode = mount(renderMode);
  let active = mode;
  mode.render();
  await setImmediate();
  const select = () => component(active.render(), "ToolbarMenu").props;
  const change = () => {
    const control = select();
    assert.equal(control.disabled, false);
    return control.onSelect("accept-edits");
  };
  const failed = change();
  assert.equal(snapshot(), draftBlock, "草稿的锁仍归草稿");
  draftView.close();
  assert.ok(snapshot(), "保存尚未结束，仍须阻塞发送");
  assert.equal(select().disabled, true);
  result.resolve(failure("未保存"));
  await failed;
  assert.equal(snapshot(), undefined);
  assert.equal(select().selectedId, "auto");
  assert.ok(mode.render().children.some((node) => node?.props?.role === "alert"));

  const saved = change();
  mode.close();
  active = mount(renderMode);
  active.render();
  await setImmediate();
  assert.equal(reads, 1, "切回 Gemini 时先等待未完成的保存");
  loaded = "accept-edits";
  result.resolve(catalog(loaded));
  await saved;
  await setImmediate();
  assert.equal(select().selectedId, "accept-edits");
  assert.equal(snapshot(), undefined);
  assert.equal(reads, 2);
  active.close();
});

test("工具审批只回复发起会话，超时错误保留到关闭或下一张审批", async () => {
  const { react, mount } = hooks();
  const requests = [];
  let pending = { id: "one", title: "运行工具", directory: "/demo", target: "tool" };
  let poll;
  const slots = client({
    react, conversation: { blocks: {} },
    async invoke(command, data) {
      requests.push([command, { ...data }]);
      if (data.decision === "inspect") return pending;
      if (data.requestId === "one") throw new Error("审批已超时");
      return { ok: true };
    },
    timers: { setTimeout: (callback) => { poll = callback; }, clearTimeout() {} },
  });
  const dock = slots.get("conversation.input.dock:" + preset)({ ...props,
    useSession: (select) => select({ running: true }),
    renderFactorySlot: (type, props) => ({ type, props }),
  });
  const view = mount(() => dock.type(dock.props));
  assert.equal(view.render(), null);
  await setImmediate();
  const card = view.render();
  assert.equal(card.props["aria-label"], "Antigravity 审批");
  const nativeCard = card.children[0];
  assert.equal(nativeCard.type, "conversation.approval.card");
  assert.equal(nativeCard.props.description, "/demo\ntool");
  await assert.rejects(nativeCard.props.onAllow(), /审批已超时/);
  pending = null;
  await poll();
  assert.match(view.render().children[1].children[0].children[0], /审批已超时/);
  pending = { id: "two", title: "下一次审批" };
  await poll();
  assert.equal(view.render().children[1], "", "新审批不继承旧报错");
  await view.render().children[0].props.onReject();
  assert.equal(view.render(), null);
  assert.deepEqual(requests.filter(([, data]) => data.decision !== "inspect"), [
    ["acp_workbench_confirmation", { sessionId: "session", requestId: "one", decision: "allow" }],
    ["acp_workbench_confirmation", { sessionId: "session", requestId: "two", decision: "reject" }],
  ]);
  view.close();
});

test("已有缓存的无工作区会话可选目录、取消重选，选模面板成功后同步输入栏", async () => {
  const { react, mount } = hooks();
  const blocks = sendBlocks();
  const calls = [];
  const selected = [];
  let running = false, ready = false, dismissed = false;
  const slots = client({
    react, nativePermission, conversation: { blocks },
    modelDirectories: { directoryFor: () => ({ select: async (model) => { selected.push(model); return { ok: true }; } }) },
    fetch: async (_url, { body }) => {
      const { action } = JSON.parse(body);
      calls.push(action);
      if (action === "project") return failure("confirmation_required", { id: "project", kind: "project" });
      if (action === "discover") {
        ready = true;
        return Response.json({ models: [{ id: "fast", name: "Gemini Fast" }] });
      }
      return ready ? catalog() : failure("project_required");
    },
    invoke: async (_command, { decision }) => {
      if (decision === "cancel") return { ok: true, projectRequired: true };
      ready = true;
      return { ok: true };
    },
  });
  const entry = slots.get(permission)({ ...props, useSession: (select) => select({ running, pendingSubmissions: [] }) });
  const mode = mount(() => entry.type(entry.props));
  mode.render();
  await setImmediate();
  await button(mode.render(), "选择项目目录").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("cancel");
  await button(mode.render(), "选择项目目录").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("once");
  mode.render();
  await setImmediate();
  assert.equal(blocks.storeFor(props.sessionId).getSnapshot(), undefined);
  assert.deepEqual(calls, ["modes", "project", "project", "modes"]);

  ready = false;
  running = true;
  mode.render();
  running = false;
  mode.render();
  await setImmediate();
  assert.ok(blocks.storeFor(props.sessionId).getSnapshot());
  const pane = slots.get("conversation.input.model.pane:" + preset)({ ...props, dismiss: () => { dismissed = true; } });
  const setup = mount(() => pane.type(pane.props));
  setup.render();
  await setImmediate();
  button(setup.render(), "Gemini Fast").props.onClick();
  await setImmediate();
  assert.deepEqual(selected.map(({ provider, model }) => [provider, model]), [[preset, "fast"]]);
  assert.equal(dismissed, true);
  mode.render();
  await setImmediate();
  assert.equal(blocks.storeFor(props.sessionId).getSnapshot(), undefined);
  setup.close();
  mode.close();
});

test("登录重检的项目确认过期后仍可重检，授权后解除锁定且不重发", async () => {
  const { react, mount } = hooks();
  const blocks = sendBlocks();
  const calls = [];
  const copied = [];
  let expired = false, confirmed = false, running = false;
  let offered = 0;
  const slots = client({
    react, conversation: { blocks }, navigator: { clipboard: { writeText: async (value) => copied.push(value) } },
    async fetch(_url, { body }) {
      const { action } = JSON.parse(body);
      calls.push(action);
      if (action === "recover") {
        if (!confirmed) return failure("confirmation_required", { id: "project-" + ++offered, kind: "project" });
        expired = false;
      }
      return expired ? failure("needs_login") : catalog();
    },
    invoke: async (_command, { requestId }) => {
      if (requestId === "project-1") throw "确认请求已过期，请重新加载 Gemini 模型";
      assert.equal(requestId, "project-2");
      confirmed = true;
      return { ok: true };
    },
  });
  const entry = slots.get("conversation.input.right:" + preset)({ ...props,
    useSession: (select) => select({ running, pendingSubmissions: [] }),
  });
  const picker = entry.type(entry.props);
  const mode = mount(() => picker.type(picker.props));
  mode.render();
  await setImmediate();
  expired = true;
  running = true;
  mode.render();
  running = false;
  mode.render();
  await setImmediate();
  const invalid = mode.render();
  assert.ok(blocks.storeFor(props.sessionId).getSnapshot());
  for (const label of children(invalid, "label")) assert.equal(label.children[1].props.disabled, true);
  const item = component(invalid, "LoginRecovery");
  const login = mount(() => item.type(item.props)).render();
  assert.equal(new URL(children(login, "a")[0].props.href).hostname, "antigravity.google");
  await button(login, "复制登录命令").props.onClick();
  assert.deepEqual(copied, ["agy acp --login"]);
  await button(login, "登录后重检").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("once");
  const timedOut = mode.render();
  assert.ok(timedOut.children.some((node) => node?.props?.role === "alert" && node.children[0].includes("确认请求已过期")));
  assert.ok(blocks.storeFor(props.sessionId).getSnapshot());
  await button(timedOut, "重试连接").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("once");
  assert.deepEqual(calls, ["modes", "modes", "recover", "recover", "recover"]);
  mode.render();
  await setImmediate();
  assert.equal(blocks.storeFor(props.sessionId).getSnapshot(), undefined);
  assert.ok(!component(mode.render(), "ToolbarMenu").props.disabled);
  mode.close();
});

test("新建绑定在取消和确认超时后仍重试原操作", async () => {
  const { react, mount } = hooks();
  const actions = [];
  let offers = 0;
  let ready = false;
  const slots = client({
    react, conversation: { blocks: sendBlocks() },
    async fetch(_url, { body }) {
      const { action } = JSON.parse(body);
      actions.push(action);
      if (action === "new_binding" && !ready) {
        return failure("confirmation_required", { id: String(++offers), kind: "project" });
      }
      return ready ? catalog() : failure("binding_missing");
    },
    async invoke(_command, { requestId, decision }) {
      if (requestId === "1") {
        assert.equal(decision, "cancel");
        return { projectRequired: false };
      }
      if (requestId === "2") throw "确认已过期";
      ready = true;
      return {};
    },
  });
  const entry = slots.get("conversation.input.right:" + preset)(props);
  const picker = entry.type(entry.props);
  const mode = mount(() => picker.type(picker.props));
  mode.render();
  await setImmediate();
  await button(mode.render(), "以新 Gemini 会话继续（仅发送本轮）").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("cancel");
  await button(mode.render(), "重试连接").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("once");
  await button(mode.render(), "重试连接").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("once");
  mode.render();
  await setImmediate();
  assert.deepEqual(actions, ["modes", "new_binding", "new_binding", "new_binding", "new_binding"]);
  mode.close();
});

test("模式栏按开会话失败原因提供对应动作", async () => {
  for (const [code, action] of [
    ["binding_missing", "以新 Gemini 会话继续（仅发送本轮）"],
    ["resume_failed", "以新 Gemini 会话继续（仅发送本轮）"],
    ["session_limit", "重试连接"], ["session_in_use", "重试连接"],
    ["project_changed", null], ["session_promoted", null], ["promotion_conflict", null],
  ]) {
    const { react, mount } = hooks();
    const slots = client({ react, conversation: { blocks: sendBlocks() }, fetch: async () => failure(code) });
    const entry = slots.get("conversation.input.right:" + preset)(props);
    const picker = entry.type(entry.props);
    const mode = mount(() => picker.type(picker.props));
    mode.render();
    await setImmediate();
    const view = mode.render();
    assert.ok(view.children.some((node) => node?.props?.role === "alert"));
    assert.deepEqual(children(view, "button").map((item) => item.children[0]), action ? [action] : []);
    mode.close();
  }
});

test("侧聊只由可见权限控件管理发送门控，取消确认和登录重检后能在原地解除门控", async () => {
  const { react, mount } = hooks();
  const blocks = sendBlocks();
  const side = "side";
  const snapshot = blocks.storeFor(side).getSnapshot;
  const calls = [];
  let ready = false;
  let running = false;
  let expired = false;
  let unlocks = 0;
  const slots = client({
    react, nativePermission, conversation: { blocks },
    sessions: { list: { subscribe: () => () => {}, getSnapshot: () => ({ byId: { [side]: { origin: "side" } } }) } },
    async fetch(_url, { body }) {
      const { action } = JSON.parse(body);
      calls.push(action);
      if (!ready) return failure("confirmation_required", { id: "confirm", kind: "project" });
      if (action === "recover") expired = false;
      return expired ? failure("needs_login") : catalog();
    },
    async invoke(_command, { decision }) {
      if (decision !== "cancel") ready = true;
      return {};
    },
  });
  const slot = slots.get(permission);
  assert.equal(slot({ ...props, sessionId: side }), null, "隐藏的原生输入栏不能再创建检查门控");
  const entry = slot({ ...props, sessionId: side, sideComposer: true, onAccessReady: () => unlocks++,
    useSession: (select) => select({ running, pendingSubmissions: [] }) });
  const mode = mount(() => entry.type(entry.props));
  const render = async () => { mode.render(); await setImmediate(); return mode.render(); };
  await component(await render(), "SetupConfirmation").props.onDecision("cancel");
  assert.ok(snapshot());
  button(mode.render(), "重试连接").props.onClick();
  await component(await render(), "SetupConfirmation").props.onDecision("once");
  await render();
  assert.equal(snapshot(), undefined);
  expired = true;
  running = true;
  mode.render();
  running = false;
  const recovery = component(await render(), "LoginRecovery");
  assert.ok(snapshot());
  await recovery.props.onRetry();
  const readyView = await render();
  assert.equal(snapshot(), undefined);
  assert.ok(!component(readyView, "ToolbarMenu").props.disabled);
  assert.equal(unlocks, 2);
  assert.deepEqual(calls, ["modes", "modes", "modes", "modes", "recover"]);
  mode.close();
});

test("明确重绑已无必要时回到 modes，不重复提交 new_binding", async () => {
  const { react, mount } = hooks();
  const blocks = sendBlocks();
  const actions = [];
  const slots = client({
    react, conversation: { blocks },
    async fetch(_url, { body }) {
      const { action } = JSON.parse(body);
      actions.push(action);
      if (action === "new_binding") return failure("rebind_not_needed");
      return actions.length === 1 ? failure("binding_missing") : catalog();
    },
  });
  const entry = slots.get("conversation.input.right:" + preset)(props);
  const picker = entry.type(entry.props);
  const mode = mount(() => picker.type(picker.props));
  mode.render();
  await setImmediate();
  await button(mode.render(), "以新 Gemini 会话继续（仅发送本轮）").props.onClick();
  mode.render();
  await setImmediate();
  assert.deepEqual(actions, ["modes", "new_binding", "modes"]);
  assert.equal(blocks.storeFor(props.sessionId).getSnapshot(), undefined);
  mode.close();
});

for (const first of [0, 1]) for (const code of ["confirmation_required", "needs_login"]) {
  test(`同会话实例 ${first} 先占门控时，一次 ${code} 恢复解锁两个实例且不重复请求`, async () => {
    const { react, mount } = hooks();
    const blocks = sendBlocks();
    const snapshot = blocks.storeFor(props.sessionId).getSnapshot;
    const calls = [];
    let ready = false;
    const slots = client({
      react, conversation: { blocks },
      async fetch(_url, { body }) {
        const { action } = JSON.parse(body);
        calls.push(action);
        if (action === "recover") ready = true;
        return ready ? catalog() : failure(code, code === "confirmation_required" ? { id: "one", kind: "project" } : undefined);
      },
      async invoke(_command, { decision }) {
        ready = decision === "once";
        return {};
      },
    });
    const entry = slots.get("conversation.input.right:" + preset)(props);
    const picker = entry.type(entry.props);
    const modes = [mount(() => picker.type(picker.props)), mount(() => picker.type(picker.props))];
    modes[first].render();
    modes[1 - first].render();
    await setImmediate();
    const visible = modes[0];
    assert.ok(snapshot());
    if (code === "needs_login") {
      await component(visible.render(), "LoginRecovery").props.onRetry();
      assert.deepEqual(calls, ["modes", "modes", "recover"]);
    } else {
      await component(visible.render(), "SetupConfirmation").props.onDecision("cancel");
      button(visible.render(), "重试连接").props.onClick();
      visible.render();
      await setImmediate();
      await component(visible.render(), "SetupConfirmation").props.onDecision("once");
      visible.render();
      await setImmediate();
      assert.deepEqual(calls, ["modes", "modes", "modes", "modes"]);
    }
    assert.equal(snapshot(), undefined);
    for (const mode of modes) {
      const view = mode.render();
      assert.equal(Boolean(component(view, "ToolbarMenu").props.disabled), false);
      assert.equal(view.children.some((node) => node?.props?.role === "alert"), false);
      mode.close();
    }
  });
}

function deepFind(root, predicate) {
  if (Array.isArray(root)) {
    for (const child of root) {
      const found = deepFind(child, predicate);
      if (found) return found;
    }
    return undefined;
  }
  if (!root || typeof root !== "object") return undefined;
  if (predicate(root)) return root;
  for (const child of root.children ?? []) {
    const found = deepFind(child, predicate);
    if (found) return found;
  }
  return undefined;
}

function deepFindAll(root, predicate, found = []) {
  if (Array.isArray(root)) {
    for (const child of root) deepFindAll(child, predicate, found);
    return found;
  }
  if (!root || typeof root !== "object") return found;
  if (predicate(root)) found.push(root);
  for (const child of root.children ?? []) deepFindAll(child, predicate, found);
  return found;
}

const findButton = (view, label) => deepFind(view,
  (node) => node.type === "button" && (node.children ?? [])[0] === label);
const followed = (overrides = {}) => ({
  source: "dsh",
  presetId: "ptc",
  presetName: "PTC",
  personaConfigured: true,
  personaSummary: "You are a coding agent powered by the {{model}} model.",
  ...overrides,
});
const cardPreset = (overrides = {}) => ({
  recallMemory: false, goalTool: false, workspaceRead: false, workspaceSearch: false,
  enabled: true, applyState: "applied", follow: followed(), ...overrides,
});
const personaText = (view) => deepFind(view, (node) => node.props?.["data-antigravity-persona"])?.children[0];

test("工作台模型设置页注册 Gemini 卡片，角色只读跟随且四个工具恒为固定开启", async () => {
  const { react, mount } = hooks();
  const calls = [];
  const slots = client({
    react, conversation: {},
    invoke: async (command) => {
      calls.push(command);
      // 旧视图里的 false 也必须渲染成固定开启，不能再出现可取消的复选框。
      return cardPreset({ workspaceRead: true });
    },
  });
  const card = slots.get("settings.models.footer:" + preset);
  assert.equal(typeof card, "function", "页尾卡必须按插件 settingsNs 注册成组件");
  const view = mount(() => card());
  assert.equal(view.render(), null, "读取完成前不渲染空卡");
  await setImmediate();
  const rendered = view.render();
  assert.equal(rendered.props["data-antigravity-settings"], "card");
  assert.deepEqual(calls, ["acp_get_preset"]);
  assert.equal(deepFind(rendered, (node) => node.type === "textarea"), undefined, "角色不再可编辑");
  assert.equal(
    deepFind(rendered, (node) => node.props?.["data-antigravity-follow-name"]).children[0],
    "角色跟随 DSH 预设：PTC",
  );
  assert.match(personaText(rendered), /人设摘要：You are a coding agent/u);
  assert.equal(deepFindAll(rendered, (node) => node.type === "input" && node.props?.type === "checkbox").length, 0,
    "不再渲染可取消的工具复选框");
  const fixed = deepFind(rendered, (node) => node.props?.["data-antigravity-fixed-tools"]);
  assert.ok(fixed, "固定开启状态必须常驻");
  assert.match(fixed.children[0], /固定开启/u);
  assert.match(fixed.props["aria-label"], /固定开启/u);
  assert.equal(fixed.props.tabIndex, 0, "说明必须可聚焦");
  for (const label of ["全部关闭", "只读", "全部开启", "保存"]) {
    assert.equal(findButton(rendered, label), undefined, `${label} 快捷按钮必须删除`);
  }
  assert.equal(deepFind(rendered, (node) => node.props?.["data-antigravity-save"]), undefined);
  view.close();
});

test("无 persona 时说明默认行为；旧自定义角色明示停用并可一次性移除", async () => {
  const { react, mount } = hooks();
  const invokes = [];
  let retired = false;
  const slots = client({
    react, conversation: {},
    invoke: async (command, args) => {
      invokes.push([command, args]);
      if (command === "acp_get_preset") {
        return cardPreset({
          enabled: true,
          follow: followed({ personaConfigured: false, personaSummary: undefined }),
          ...(retired ? {} : { legacyRole: "旧手填角色" }),
        });
      }
      if (command === "acp_save_preset") {
        assert.equal(invokes.filter(([name]) => name === "acp_get_preset").length > 1, true,
          "停用旧角色前必须复核启用位");
        retired = true;
        return cardPreset({ follow: followed({ personaConfigured: false, personaSummary: undefined }) });
      }
      throw new Error("unexpected " + command);
    },
  });
  const view = mount(() => slots.get("settings.models.footer:" + preset)());
  view.render();
  await setImmediate();
  const rendered = view.render();
  assert.equal(personaText(rendered), "当前预设未配置人设，使用默认行为");
  const legacy = deepFind(rendered, (node) => node.props?.["data-antigravity-legacy-role"]);
  assert.ok(legacy, "旧角色必须显式展示停用状态");
  assert.match(deepFind(legacy, (node) => node.props?.className === "xlink-antigravity-warning").children[0],
    /旧自定义角色已停用/);
  const retire = deepFind(rendered, (node) => node.props?.["data-antigravity-retire-role"]);
  assert.ok(retire, "必须提供一次性停用入口");
  retire.props.onClick();
  await setImmediate();
  const save = invokes.filter(([name]) => name === "acp_save_preset").at(-1);
  assert.deepEqual({
    ...save[1],
    preferences: { ...save[1].preferences },
  }, {
    preferences: { recallMemory: true, goalTool: true, workspaceRead: true, workspaceSearch: true },
    retireLegacyRole: true,
  }, "停用旧角色只提交固定工具与显式停用位");
  assert.equal(deepFind(view.render(), (node) => node.props?.["data-antigravity-legacy-role"]), undefined);
  view.close();
});

test("损坏的预设只提供保留原件后保存", async () => {
  const { react, mount } = hooks();
  let saved = null;
  const slots = client({
    react, conversation: {},
    invoke: async (command, args) => {
      if (command === "acp_get_preset") {
        return cardPreset({
          follow: followed({ personaConfigured: false, personaSummary: undefined }),
          recoverable: true,
          warning: "损坏的原预设已保留在 /tmp/xlink-gemini-preset.json.corrupt-01",
        });
      }
      if (command === "acp_save_preset") {
        saved = { ...args, preferences: { ...args.preferences } };
        return cardPreset({ follow: followed({ personaConfigured: false, personaSummary: undefined }) });
      }
      throw new Error("unexpected " + command);
    },
  });
  const view = mount(() => slots.get("settings.models.footer:" + preset)());
  view.render();
  await setImmediate();
  const rendered = view.render();
  assert.equal(deepFind(rendered, (node) => node.props?.["data-antigravity-save"]), undefined,
    "损坏时普通保存会失败，不应摆在按钮里");
  const recover = deepFind(rendered, (node) => node.props?.["data-antigravity-recover"]);
  assert.ok(recover, "recoverable 时必须提供保留损坏原件的保存");
  assert.match(
    deepFind(rendered, (node) => node.props?.className === "xlink-antigravity-warning").children[0],
    /corrupt-01/,
  );
  recover.props.onClick();
  await setImmediate();
  assert.deepEqual(saved, {
    preferences: {
      recallMemory: true, goalTool: true, workspaceRead: true, workspaceSearch: true,
    },
    recover: true,
  });
  view.close();
});

test("读取预设失败时显示错误与重试，恢复后渲染跟随状态", async () => {
  const { react, mount } = hooks();
  let fail = true;
  const slots = client({
    react, conversation: {},
    invoke: async () => {
      if (fail) throw new Error("读取失败");
      return cardPreset({ follow: followed({ presetName: "恢复预设", personaSummary: "恢复人设" }) });
    },
  });
  const view = mount(() => slots.get("settings.models.footer:" + preset)());
  assert.equal(view.render(), null);
  await setImmediate();
  const failed = view.render();
  assert.equal(failed.props["data-antigravity-settings"], "error");
  assert.match(
    deepFind(failed, (node) => node.props?.className === "xlink-antigravity-error").children[0],
    /读取失败/,
  );
  const retry = deepFind(failed, (node) => node.props?.["data-antigravity-retry"]);
  assert.ok(retry, "读取失败必须提供重试入口");
  fail = false;
  retry.props.onClick();
  view.render();
  await setImmediate();
  const recovered = view.render();
  assert.equal(recovered.props["data-antigravity-settings"], "card");
  assert.equal(
    deepFind(recovered, (node) => node.props?.["data-antigravity-follow-name"]).children[0],
    "角色跟随 DSH 预设：恢复预设",
  );
  assert.match(personaText(recovered), /恢复人设/u);
  view.close();
});

test("Gemini 在壳设置中关闭时卡片只读并给出提示", async () => {
  const { react, mount } = hooks();
  const slots = client({
    react, conversation: {},
    invoke: async () => cardPreset({
      recallMemory: true, enabled: false, recoverable: true, warning: "损坏", legacyRole: "旧角色",
    }),
  });
  const view = mount(() => slots.get("settings.models.footer:" + preset)());
  view.render();
  await setImmediate();
  const rendered = view.render();
  const closed = deepFind(rendered, (node) => node.props?.["data-antigravity-closed"]);
  assert.ok(closed, "关闭态必须说明已在壳设置中关闭");
  assert.match(closed.children[0], /已在壳设置中关闭/);
  assert.equal(deepFind(rendered, (node) => node.type === "textarea"), undefined);
  assert.equal(deepFindAll(rendered, (node) => node.type === "input" && node.props?.type === "checkbox").length, 0,
    "关闭态也不再出现工具复选框");
  assert.ok(deepFind(rendered, (node) => node.props?.["data-antigravity-follow"]), "关闭态仍显示跟随状态");
  assert.ok(deepFind(rendered, (node) => node.props?.["data-antigravity-legacy-role"]),
    "关闭态仍提示旧角色已停用");
  const fixed = deepFind(rendered, (node) => node.props?.["data-antigravity-fixed-tools"]);
  assert.ok(fixed, "关闭态同样显示固定开启状态");
  for (const label of ["全部关闭", "只读", "全部开启", "保存"]) {
    assert.equal(findButton(rendered, label), undefined, `${label} 快捷按钮必须删除`);
  }
  assert.equal(deepFind(rendered, (node) => node.props?.["data-antigravity-retire-role"]), undefined,
    "关闭态不能提供写动作");
  assert.equal(deepFind(rendered, (node) => node.props?.["data-antigravity-recover"]), undefined,
    "禁用态的恢复入口在壳设置，卡片不提供可写动作");
  assert.equal(deepFind(rendered, (node) => node.props?.className === "xlink-antigravity-status"
    && node.children?.[0] === "已保存，重启工作台后生效"), undefined, "关闭态不能显示保存成功状态");
  view.close();
});

test("停用旧角色前复核启用位：壳设置关闭后拒绝写入", async () => {
  const { react, mount } = hooks();
  let enabled = true;
  let saves = 0;
  const slots = client({
    react, conversation: {},
    invoke: async (command) => {
      if (command === "acp_get_preset") {
        return cardPreset({ enabled, ...(enabled ? { legacyRole: "旧角色" } : {}) });
      }
      if (command === "acp_save_preset") { saves += 1; return cardPreset(); }
      throw new Error("unexpected " + command);
    },
  });
  const view = mount(() => slots.get("settings.models.footer:" + preset)());
  view.render();
  await setImmediate();
  enabled = false;
  const retire = deepFind(view.render(), (node) => node.props?.["data-antigravity-retire-role"]);
  assert.ok(retire);
  retire.props.onClick();
  await setImmediate();
  assert.equal(saves, 0, "壳设置已关闭时不许写盘");
  const rendered = view.render();
  assert.ok(deepFind(rendered, (node) => node.props?.["data-antigravity-closed"]));
  assert.match(
    deepFind(rendered, (node) => node.props?.className === "xlink-antigravity-error").children[0],
    /已在壳设置中关闭/,
  );
  view.close();
});

test("停用旧角色失败时保留提示与重试入口", async () => {
  const { react, mount } = hooks();
  let saves = 0;
  const slots = client({
    react, conversation: {},
    invoke: async (command) => {
      if (command === "acp_get_preset") return cardPreset({ legacyRole: "旧角色" });
      if (command === "acp_save_preset") {
        saves += 1;
        throw new Error("磁盘只读");
      }
      throw new Error("unexpected " + command);
    },
  });
  const view = mount(() => slots.get("settings.models.footer:" + preset)());
  view.render();
  await setImmediate();
  deepFind(view.render(), (node) => node.props?.["data-antigravity-retire-role"]).props.onClick();
  await setImmediate();
  assert.equal(saves, 1);
  const rendered = view.render();
  assert.equal(
    deepFind(rendered, (node) => node.props?.className === "xlink-antigravity-error").children[0],
    "磁盘只读",
  );
  assert.ok(deepFind(rendered, (node) => node.props?.["data-antigravity-legacy-role"]), "失败后提示不能丢");
  assert.ok(deepFind(rendered, (node) => node.props?.["data-antigravity-retire-role"]), "失败后仍可重试");
  view.close();
});

test("工作台 capability 只放行预设读取与保存，说明覆盖确认与 recover 备份", () => {
  const capability = JSON.parse(readFileSync(new URL("../../../src-tauri/capabilities/harness-remote.json", import.meta.url), "utf8"));
  assert.ok(capability.permissions.includes("allow-acp-preset"));
  const permission = JSON.parse(readFileSync(new URL("../../../src-tauri/permissions/app-commands.json", import.meta.url), "utf8"))
    .permission.find((entry) => entry.identifier === "allow-acp-preset");
  assert.deepEqual(permission.commands.allow, ["acp_get_preset", "acp_save_preset"]);
  assert.match(permission.description, /acp_workbench_confirmation/);
  assert.match(permission.description, /corrupt-/);
  assert.match(permission.description, /follows the current DSH Agent preset|旧自定义角色|legacy hand-written role/u);
});
