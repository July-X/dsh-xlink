window.__ModuleLoader__.load({
  id: "xlink-antigravity-native",
  factory(require) {
    const { createElement: e, useEffect, useState } = require("react");
    const preset = "xlink-antigravity-native";
    const path = "/api/xlink-antigravity-mode";
    const fallbackModes = [
      { id: "default", name: "默认" },
      { id: "accept-edits", name: "接受编辑" },
      { id: "auto", name: "自动" },
      { id: "plan", name: "计划" },
    ];
    const labels = { "default": "默认", "accept-edits": "接受编辑", "auto": "自动", "plan": "计划" };
    const modeName = (item) => labels[item.id] ?? item.name ?? item.id;

    function ModePicker({ sessionId, useProjection, useSession }) {
      if (useProjection("agentPreset") !== preset) return null;
      return e(ModeSelect, { key: sessionId, sessionId, useSession });
    }

    function ModeSelect({ sessionId, useSession }) {
      const running = useSession((state) => state.running || state.pendingSubmissions.length > 0);
      const [modes, setModes] = useState(fallbackModes);
      const [mode, setMode] = useState("default");
      const [commands, setCommands] = useState([]);
      const [error, setError] = useState("");
      const send = async (payload) => {
        const response = await fetch(path, {
          method: "POST", headers: { "content-type": "application/json" },
          body: JSON.stringify({ sessionId, ...payload }),
        });
        const data = await response.json().catch(() => ({}));
        if (!response.ok || data.error) throw new Error(data.error ?? "无法读取 Gemini 模式");
        return data;
      };
      useEffect(() => {
        let alive = true;
        send({ action: "modes" }).then((data) => {
          if (!alive) return;
          if (Array.isArray(data.modes) && data.modes.length) setModes(data.modes);
          if (typeof data.mode === "string" && data.mode) setMode(data.mode);
          if (Array.isArray(data.commands)) setCommands(data.commands);
        }).catch((reason) => { if (alive) setError(reason?.message ?? "无法读取 Gemini 模式"); });
        return () => { alive = false; };
      }, [sessionId]);
      const change = async (event) => {
        const next = event.target.value;
        setMode(next);
        setError("");
        try {
          await send({ action: "set", mode: next });
        } catch (reason) {
          setError(reason?.message ?? "无法切换模式");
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
      return e("span", {
        style: { display: "inline-flex", alignItems: "center", gap: 10 },
        title: "Antigravity CLI 模式与命令",
      },
        e("label", { style: labelStyle, title: "Antigravity CLI 模式：默认 / 接受编辑 / 自动 / 计划" },
          e("span", { style: caption }, "模式"),
          e("select", { value: mode, disabled: running, onChange: change, style: selectStyle },
            modes.map((item) => e("option", { key: item.id, value: item.id }, modeName(item))))),
        commands.length > 0 && e("label", { style: labelStyle, title: "Antigravity CLI 命令" },
          e("span", { style: caption }, "命令"),
          e("select", { value: "", disabled: running, onChange: runCommand, style: selectStyle },
            e("option", { value: "" }, "运行命令…"),
            commands.map((item) => e("option", { key: item.name, value: item.name, title: item.description }, `/${item.name}`)))),
        error && e("span", { role: "alert", style: { color: "#e5484d", fontSize: 11 } }, error));
    }

    return {
      inject: ["slots"],
      apply(ctx) {
        const name = "conversation.input.right";
        ctx.effect(() => ctx.slots.inject(name, () => ctx.slots.register({ name, id: preset }, ModePicker)));
      },
    };
  },
});
