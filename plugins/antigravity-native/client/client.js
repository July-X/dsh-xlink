window.__ModuleLoader__.load({
  id: "xlink-antigravity-native",
  factory(require) {
    const { createElement: e, useEffect, useState } = require("react");
    const preset = "xlink-antigravity-native";
    const path = "/api/xlink-antigravity-mode";
    const pendingSaves = new Map();
    const labels = { "default": "默认", "accept-edits": "接受编辑", "auto": "自动", "plan": "计划" };
    const modeName = (item) => labels[item.id] ?? item.name ?? item.id;

    function ModePicker({ sessionId, useProjection, useSession, blocks }) {
      const agentPreset = useProjection("agentPreset");
      const provider = useProjection("modelSelection", (state) => (state?.next ?? state?.lastUsed)?.provider);
      if (agentPreset !== preset || provider !== preset) return null;
      return e(ModeSelect, { key: sessionId, sessionId, useSession, blocks });
    }

    function ModeSelect({ sessionId, useSession, blocks }) {
      const running = useSession((state) => state.running || state.pendingSubmissions.length > 0);
      const [catalog, setCatalog] = useState(null);
      const [error, setError] = useState("");
      const [saving, setSaving] = useState(false);
      const send = async (payload, signal) => {
        const response = await fetch(path, {
          method: "POST", headers: { "content-type": "application/json" },
          body: JSON.stringify({ sessionId, ...payload }),
          signal,
        });
        const data = await response.json().catch(() => ({}));
        if (!response.ok || data.error) throw new Error(data.error ?? "无法读取 Gemini 模式");
        return data;
      };
      useEffect(() => {
        const controller = new AbortController();
        const { signal } = controller;
        Promise.resolve(pendingSaves.get(sessionId)).catch(() => {}).then(() =>
          send({ action: "modes" }, signal)).then((data) => {
          if (!signal.aborted) setCatalog(data);
        }).catch((reason) => { if (!signal.aborted) setError(reason?.message ?? "无法读取 Gemini 模式"); });
        return () => controller.abort();
      }, [sessionId]);
      const change = async (event) => {
        const next = event.target.value;
        const store = blocks.storeFor(sessionId);
        if (store.getSnapshot()) return;
        const block = { reason: "正在切换 Gemini 模式…" };
        blocks.set(sessionId, block);
        setSaving(true);
        setError("");
        const request = send({ action: "set", mode: next });
        pendingSaves.set(sessionId, request);
        try {
          setCatalog(await request);
        } catch (reason) {
          setError(reason?.message ?? "无法切换模式");
        } finally {
          pendingSaves.delete(sessionId);
          if (store.getSnapshot() === block) blocks.set(sessionId, undefined);
          setSaving(false);
        }
      };
      const runCommand = async (event) => {
        const command = event.target.value;
        if (!command) return;
        event.target.value = "";
        setError("");
        try {
          await send({ action: "run", command });
        } catch (reason) {
          setError(reason?.message ?? "无法运行命令");
        }
      };
      const selectStyle = {
        fontSize: 12, padding: "2px 4px", borderRadius: 6,
        border: "1px solid var(--dsw-alias-border-secondary, #3a3f45)",
        background: "transparent", color: "inherit",
      };
      const labelStyle = { display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12 };
      const caption = { color: "var(--dsw-alias-label-secondary, #8a8f98)" };
      const { modes = [], mode = "", commands = [] } = catalog ?? {};
      return e("span", {
        style: { display: "inline-flex", alignItems: "center", gap: 10 },
        title: "Antigravity CLI 模式与命令",
      },
        modes.length > 0 && e("label", { style: labelStyle, title: "Antigravity CLI 模式：默认 / 接受编辑 / 自动 / 计划" },
          e("span", { style: caption }, "模式"),
          e("select", { value: mode, disabled: running || saving, onChange: change, style: selectStyle },
            !mode && e("option", { value: "", disabled: true }, "沿用 CLI 当前模式"),
            modes.map((item) => e("option", { key: item.id, value: item.id }, modeName(item))))),
        commands.length > 0 && e("label", { style: labelStyle, title: "Antigravity CLI 命令" },
          e("span", { style: caption }, "命令"),
          e("select", { value: "", disabled: running || saving, onChange: runCommand, style: selectStyle },
            e("option", { value: "" }, "运行命令…"),
            commands.map((item) => e("option", { key: item.name, value: item.name, title: item.description }, `/${item.name}`)))),
        !catalog && !error && e("span", { role: "status", style: caption }, "正在读取 CLI 选项…"),
        saving && e("span", { role: "status", style: caption }, "正在切换 Gemini 模式…"),
        error && e("span", { role: "alert", style: { color: "#e5484d", fontSize: 11 } }, error));
    }

    return {
      inject: ["slots", "conversation"],
      apply(ctx) {
        const name = "conversation.input.right";
        const blocks = ctx.conversation.blocks;
        ctx.effect(() => ctx.slots.inject(name, () => ctx.slots.register({ name, id: preset },
          (props) => e(ModePicker, { ...props, blocks }))));
      },
    };
  },
});
