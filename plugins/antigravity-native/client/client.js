window.__ModuleLoader__.load({
  id: "xlink-antigravity-native",
  factory(require) {
    const { createElement: e, useState } = require("react");
    const preset = "xlink-antigravity-native";
    const path = "/api/xlink-antigravity-models";

    function ModelPicker({ sessionId, useProjection, useSession }) {
      if (useProjection("agentPreset") !== preset) return null;
      return e(Models, { key: sessionId, sessionId, useSession });
    }

    function Models({ sessionId, useSession }) {
      const running = useSession(state => state.running || state.pendingSubmissions.length > 0);
      const [result, setResult] = useState(null);
      const [busy, setBusy] = useState(false);
      const [error, setError] = useState("");
      const update = async (action, model) => {
        if (busy || running) return;
        setBusy(true);
        setError("");
        try {
          const response = await fetch(path, { method: "POST", headers: { "content-type": "application/json" },
            body: JSON.stringify({ sessionId, action, model }) });
          const data = await response.json();
          if (!response.ok || !Array.isArray(data.models)) throw new Error(data.error ?? "无法加载 Gemini 模型");
          setResult(data);
        } catch (error) {
          setError(error?.message || "无法连接 Antigravity");
        } finally {
          setBusy(false);
        }
      };
      return e("div", { key: sessionId },
        e("button", { type: "button", disabled: busy || running, onClick: () => update("models") },
          busy ? "连接 Antigravity…" : result ? "刷新 Gemini 模型" : "加载 Gemini 模型"),
        result && e("select", { "aria-label": "Gemini 模型", disabled: busy || running, value: result.selected ?? "",
          onChange: event => update("select", event.target.value) },
          e("option", { value: "", disabled: true }, "选择 Gemini 模型"),
          ...result.models.map(model => e("option", { key: model.id, value: model.id }, model.name))),
        error && e("span", { role: "alert" }, error));
    }

    return { inject: ["slots"], apply(ctx) {
      const name = "conversation.input.right";
      ctx.effect(() => ctx.slots.inject(name, () => ctx.slots.register({ name, id: preset }, ModelPicker)));
    } };
  },
});
