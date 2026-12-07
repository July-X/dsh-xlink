window.__ModuleLoader__.load({
  id: "xlink-antigravity-native",
  factory(require) {
    const { createElement: e, useEffect, useId, useRef, useState, useSyncExternalStore } = require("react");
    const {
      Button, DisclosureRow, Menu, RiskConfirmation, IconChevronDownOutlineRegular, IconCodeOutlineRegular,
      PermissionIconFullAccessMedium, PermissionIconFullAccessRegular,
      PermissionIconReadOnlyMedium, PermissionIconReadOnlyRegular,
      PermissionIconWorkspaceWriteMedium, PermissionIconWorkspaceWriteRegular,
      PermissionIconAutoReviewMedium, PermissionIconAutoReviewRegular,
      IconGaugeOutlineRegular, IconDatabaseOutlineRegular, Tooltip, useDismissOnOutsidePointer,
    } = require("@deepseek-ai/dsh-client-ui-primitives/client");
    const preset = "xlink-antigravity-native";
    const path = "/api/xlink-antigravity-mode";
    const pendingSaves = new Map();
    const emptySessionList = { subscribe: () => () => {}, getSnapshot: () => null };
    const setupChanges = new EventTarget();
    const draftLimitBlock = Symbol("Gemini draft limit");
    const setupPane = { key: preset, title: "Gemini · Antigravity" };
    const toolKind = "antigravity-tool";
    const toolStates = { pending: "等待执行", in_progress: "运行中", completed: "已完成", failed: "失败", cancelled: "已停止" };
    const toolDefinition = {
      kind: toolKind,
      target: "chat",
      match(event) {
        const data = event.data;
        if (event.type !== "plugin:antigravity/tool" || data?.version !== 1
            || typeof data.callId !== "string" || !data.callId || !["start", "update"].includes(data.phase)) return null;
        return { id: data.callId, role: data.phase };
      },
      start: (_context, { event }) => event.data,
      update: ({ state }, { event }) => ({ ...state, ...event.data }),
      buildViewNode({ state, start, key, id }) {
        if (!state || !start) return null;
        return { key, kind: toolKind, id, target: "chat", anchorSeq: start.event.seq,
          location: start.location, visibility: "visible", data: state, groupTree: "turn" };
      },
    };

    function AntigravityToolView({ node, useDisclosure }) {
      const { title, kind, status, locations, result } = node.data;
      const { expanded, toggle } = useDisclosure();
      const paths = Array.isArray(locations) ? locations.flatMap((location) =>
        typeof location?.path === "string"
          ? [Number.isSafeInteger(location.line) ? `${location.path}:${location.line}` : location.path] : []) : [];
      const text = typeof result?.text === "string" ? result.text : "";
      const description = typeof title === "string" && title ? title
        : typeof kind === "string" && kind ? kind : "工具调用";
      const label = Object.hasOwn(toolStates, status) ? toolStates[status] : toolStates.pending;
      const details = Boolean(paths.length || text);
      return e(DisclosureRow, {
        icon: e(IconCodeOutlineRegular), title: description, open: expanded,
        expandable: details, expandOnRowClick: true, onToggle: toggle, running: status === "in_progress",
        collapsedContent: e("span", { "data-antigravity-tool-status": status }, label),
        keepContentWhenOpen: true,
      }, details && e("div", { style: { padding: "0 16px 8px 24px" } },
        paths.length > 0 && e("pre", { style: { whiteSpace: "pre-wrap", overflowWrap: "anywhere" } }, paths.join("\n")),
        text && e("pre", { style: { whiteSpace: "pre-wrap", overflowWrap: "anywhere" } }, text)));
    }

    async function request(sessionId, payload, signal) {
      const response = await fetch(path, {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ sessionId, ...payload }),
        signal,
      });
      const data = await response.json().catch((reason) => {
        if (signal?.aborted || reason?.name === "AbortError") throw reason;
        return {};
      });
      if (!response.ok || data.error) {
        throw Object.assign(new Error(data.error ?? "无法连接 Antigravity，请在当前会话重试。"), { code: data.code, confirmation: data.confirmation });
      }
      return data;
    }

    function confirmation(sessionId, requestId, decision) {
      const invoke = window.__TAURI_INTERNALS__?.invoke;
      if (typeof invoke !== "function") return Promise.reject(new Error("请在 dsh-xlink 工作台内处理确认。"));
      return invoke("acp_workbench_confirmation", { sessionId, requestId, decision });
    }

    function holdSendBlock(blocks, sessionId, block) {
      const store = blocks.storeFor(sessionId);
      const claim = () => { if (!store.getSnapshot()) blocks.set(sessionId, block); };
      const unsubscribe = store.subscribe(claim);
      claim();
      return () => {
        unsubscribe();
        if (store.getSnapshot() === block) blocks.set(sessionId, undefined);
      };
    }

    function LoginRecovery({ onRetry, busy }) {
      const [notice, setNotice] = useState("");
      const command = "agy acp --login";
      const copy = async () => {
        try {
          await navigator.clipboard.writeText(command);
          setNotice("已复制登录命令");
        } catch {
          setNotice("无法自动复制，请选中下方命令复制。");
        }
      };
      return e("div", { role: "group", "aria-label": "Antigravity 登录恢复",
        style: { display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 } },
      e("span", null, "在本机终端运行 ", e("code", { style: { userSelect: "text" } }, command),
        "，使用官方 Google 登录。返回后重检不会发送草稿。"),
      e(Button, { type: "button", size: "sm", onClick: copy }, "复制登录命令"),
      e("a", { href: "https://antigravity.google/docs/ide/extensions/acp#authentication",
        target: "_blank", rel: "noopener noreferrer" }, "官方登录说明"),
      e(Button, { type: "button", size: "sm", disabled: busy, onClick: onRetry }, "登录后重检"),
      notice && e("span", { role: "status" }, notice));
    }

    function SetupConfirmation({ pending, onDecision, busy }) {
      const cli = pending.kind === "cli";
      const choices = cli ? [["continue", "确认并继续"]]
        : [["once", "仅本次允许"], ["remember", "允许并记住"]];
      return e("dialog", {
        ref: (node) => { if (node && !node.open) node.showModal(); },
        "aria-label": cli ? "确认 Antigravity CLI" : "允许 Antigravity 访问项目",
        onCancel: (event) => { event.preventDefault(); if (!busy) void onDecision("cancel"); },
        style: { width: "min(440px, 88vw)", padding: 20, color: "var(--dsw-alias-label-primary)",
          background: "var(--dsw-alias-menu-background, Canvas)",
          border: "1px solid var(--dsw-alias-border-secondary)", borderRadius: 12 },
      },
      e("strong", null, cli ? "确认 Antigravity CLI" : "允许 Antigravity 访问此项目？"),
      e("p", { style: { overflowWrap: "anywhere", userSelect: "text" } }, pending.path),
      e("p", null, cli ? "请确认该程序由 Google 官方渠道安装。"
        : "Antigravity 可能读取或修改此项目、执行命令，并把内容发给 Google 服务。"),
      e("div", { style: { display: "flex", flexWrap: "wrap", justifyContent: "end", gap: 8 } },
        e(Button, { type: "button", size: "sm", autoFocus: true, disabled: busy, onClick: () => void onDecision("cancel") }, "取消"),
        choices.map(([decision, label]) => e(Button, {
          key: decision, type: "button", variant: "primary", size: "sm", disabled: busy,
          onClick: () => void onDecision(decision),
        }, label))));
    }

    function DraftLimits({ sessionId, useInput, useProjection, useSession, conversation }) {
      const provider = useProjection("modelSelection", (state) => (state?.next ?? state?.lastUsed)?.provider);
      const attachmentIds = useInput((state) => state.attachmentIds);
      const draft = useInput((state) => state.draft);
      const running = useSession((state) => state.running);
      const [images, setImages] = useState(null);
      const enabled = provider === preset && !running;
      const hasFile = enabled && conversation.resolveDraftAttachments(attachmentIds)
        .some(({ kind }) => kind !== "image");
      useEffect(() => {
        if (!enabled || hasFile || !attachmentIds.length || attachmentIds.length > 4) return;
        let active = true;
        conversation.serializeDraftAttachments(attachmentIds).then(({ attachments }) => {
          if (active) setImages({ ids: attachmentIds, attachments });
        }).catch(() => {
          if (active) setImages({ ids: attachmentIds, error: "无法读取附件，请移除后重新添加。" });
        });
        return () => { active = false; };
      }, [enabled, hasFile, attachmentIds, conversation]);
      let error = "";
      if (enabled) {
        if (new TextEncoder().encode(draft).length > 64 * 1024) {
          error = "Gemini 每条消息最多 64 KiB，请缩短文字。";
        } else if (attachmentIds.length > 4) {
          error = "Gemini 每条消息最多支持 4 张图片。";
        } else if (hasFile) {
          error = "此 Gemini 会话支持 PNG、JPEG、WebP、GIF 图片。";
        } else if (attachmentIds.length && images?.ids === attachmentIds) {
          if (images.error) error = images.error;
          else if (images.attachments.some(({ type }) => type !== "image")) {
            error = "此 Gemini 会话支持 PNG、JPEG、WebP、GIF 图片。";
          } else if (images.attachments.some(({ data }) => data.length > 8 * 1024 * 1024)) {
            error = "单张图片编码后最多 8 MiB，请压缩后重试。";
          } else if (images.attachments.reduce((size, { data }) => size + data.length, 0) >= 24 * 1024 * 1024) {
            error = "消息和图片共计最多 24 MiB，请删减图片。";
          }
        }
      }
      const reason = error || (enabled && attachmentIds.length && images?.ids !== attachmentIds ? "正在检查 Gemini 附件…" : "");
      useEffect(() => {
        if (!reason) return;
        return holdSendBlock(conversation.blocks, sessionId, { reason, [draftLimitBlock]: true });
      }, [conversation, sessionId, reason]);
      return reason && e("div", { role: error ? "alert" : "status", style: { padding: "4px 8px" } }, reason);
    }

    function ApprovalDock({ sessionId, useSession, useProjection, renderFactorySlot }) {
      const running = useSession((state) => state.running);
      const gemini = useProjection("modelSelection", (state) =>
        state?.next?.provider === preset || state?.lastUsed?.provider === preset);
      const [{ pending, error }, setApproval] = useState({ pending: null, id: null, error: "" });
      useEffect(() => {
        const update = (next) => setApproval((current) => ({
          pending: next,
          id: next?.id ?? current.id,
          error: next && next.id !== current.id ? "" : current.error,
        }));
        if (!running || !gemini || !window.__TAURI_INTERNALS__?.invoke) {
          update(null);
          return;
        }
        let active = true, timer;
        const poll = async () => {
          try {
            const next = await confirmation(sessionId, "", "inspect");
            if (active) update(next);
          } catch {
            if (active) update(null);
          } finally {
            if (active) timer = setTimeout(poll, 350);
          }
        };
        void poll();
        return () => { active = false; clearTimeout(timer); };
      }, [sessionId, running, gemini]);
      if (!pending && !error) return null;
      const clearError = () => setApproval((current) => ({ ...current, error: "" }));
      const answer = async (decision) => {
        clearError();
        try {
          await confirmation(sessionId, pending.id, decision);
          setApproval((current) => current.id === pending.id
            ? { ...current, pending: null, error: "" } : current);
        } catch (reason) {
          setApproval((current) => current.id === pending.id
            ? { ...current, error: String(reason?.message ?? reason) } : current);
          throw reason;
        }
      };
      return e("section", {
        role: "region", "aria-label": "Antigravity 审批",
        style: { whiteSpace: "pre-wrap", overflowWrap: "anywhere" },
      },
      pending && renderFactorySlot("conversation.approval.card", {
        requestKey: pending.id,
        title: pending.title,
        description: [pending.directory, pending.target, pending.detail].filter(Boolean).join("\n"),
        canAnswer: () => true,
        onAllow: () => answer("allow"),
        onReject: () => answer("reject"),
      }),
      error && e("div", null, e("span", { role: "alert" }, error),
        e(Button, { type: "button", size: "sm", onClick: clearError }, "关闭错误提示")));
    }

    // 工作台「设置 → 模型」页尾的角色 / 工具卡：表单只属于插件自己，壳设置里
    // 不再维护第二份。样式与 openai-oauth 的账户卡同一套 --dsw-alias-* 令牌，
    // 明暗主题由工作台跟随。
    const settingsCardStyleId = "xlink-antigravity-settings-style";
    const settingsCardCss = `
.xlink-antigravity-card{border:.5px solid var(--dsw-alias-settings-card-stroke);background:var(--dsw-alias-settings-card-fill);border-radius:var(--dsw-radius-lg);padding:10px 12px;display:grid;gap:6px}
.xlink-antigravity-title{font-weight:600;line-height:1.35}
.xlink-antigravity-hint{margin:0;font-size:12px;line-height:1.45;color:var(--dsw-alias-label-secondary)}
.xlink-antigravity-warning{margin:0;font-size:12px;color:var(--dsw-alias-state-warning-primary,#b45309);white-space:pre-line;overflow-wrap:anywhere}
.xlink-antigravity-error{margin:0;font-size:12px;color:var(--dsw-alias-state-error-primary);overflow-wrap:anywhere}

.xlink-antigravity-follow{display:grid;gap:2px;font-size:12px;line-height:1.5;color:var(--dsw-alias-label-secondary);overflow-wrap:anywhere}
 .xlink-antigravity-follow-name{color:var(--dsw-alias-label-primary);font-weight:600}
 .xlink-antigravity-legacy{display:grid;gap:6px;border-top:.5px solid var(--dsw-alias-settings-card-stroke);padding-top:8px}
 .xlink-antigravity-legacy p{margin:0}

.xlink-antigravity-fixed{margin:0 -4px;padding:2px 4px;border-radius:var(--dsw-radius-sm,6px);font-size:12px;line-height:1.5;color:var(--dsw-alias-label-secondary);cursor:help;overflow-wrap:anywhere}
.xlink-antigravity-fixed:focus-visible{outline:var(--dsw-focus-ring-width,2px) solid var(--dsw-focus-ring-color,var(--dsw-alias-state-business-primary));outline-offset:2px}
.xlink-antigravity-btn{box-sizing:border-box;height:28px;padding:0 12px;border:.5px solid var(--dsw-alias-border-l3);border-radius:var(--dsw-radius-md);background:0 0;color:var(--dsw-alias-label-primary);font:inherit;font-size:12px;cursor:pointer;display:inline-flex;align-items:center;justify-content:center;flex:none}
.xlink-antigravity-btn:hover:not(:disabled){background:var(--dsw-alias-interactive-bg-hover)}
.xlink-antigravity-btn:disabled{opacity:.45;cursor:default}
.xlink-antigravity-button-row{display:flex;flex-wrap:wrap;align-items:center;gap:8px}
.xlink-antigravity-footer{display:flex;align-items:center;justify-content:space-between;gap:10px;min-height:28px}
.xlink-antigravity-footer .xlink-antigravity-status{flex:1;min-width:0}
.xlink-antigravity-status{margin:0;font-size:12px;line-height:1.45;color:var(--dsw-alias-label-secondary)}
.xlink-antigravity-recover{display:grid;gap:6px;border-top:.5px solid var(--dsw-alias-settings-card-stroke);padding-top:8px}
.xlink-antigravity-recover p{margin:0}

.xlink-antigravity-stats{display:inline-flex;min-width:0;font-size:calc(var(--dsh-content-font-size-secondary,13px) - 1px);line-height:calc(20px + var(--dsh-content-font-delta-secondary,0px))}
.xlink-antigravity-stat{display:inline-flex;align-items:center;gap:6px;box-sizing:border-box;max-width:100%;padding:1px 8px;border:0;border-radius:var(--dsw-radius-sm);background:transparent;color:var(--dsw-alias-label-tertiary);font:inherit;font-variant-numeric:tabular-nums;white-space:nowrap}
.xlink-antigravity-stat svg{width:14px;height:14px;flex:none}
.xlink-antigravity-stat--plain{cursor:default}
button.xlink-antigravity-stat{cursor:pointer}
button.xlink-antigravity-stat[aria-expanded=true]{background:var(--dsw-alias-interactive-bg-hover);color:var(--dsw-alias-label-secondary)}
@media(hover:hover){button.xlink-antigravity-stat:hover{background:var(--dsw-alias-interactive-bg-hover);color:var(--dsw-alias-label-secondary)}}
.xlink-antigravity-stat__label{min-width:0;overflow:hidden;text-overflow:ellipsis}
.xlink-antigravity-stat__sep{color:var(--dsw-alias-separator-primary);margin:0 6px}
.xlink-antigravity-stat__ring-track{fill:none;stroke:var(--dsw-alias-border-l3);stroke-width:2}
.xlink-antigravity-stat__ring-fill{fill:none;stroke:var(--dsw-alias-label-tertiary);stroke-width:2;stroke-linecap:round}
`;
    const applyStates = {
      applied: "当前工作台已应用保存的预设",
      pendingRestart: "已保存，重启工作台后生效",
      awaitingWorkbench: "等待兼容的工作台应用",
    };
    // 记忆与三个只读工具恒为开启：界面不再提供关闭入口，旧视图里的 false 也不
    // 带进草稿，保存时按固定值写回。
    const fixedTools = {
      recallMemory: true,
      goalTool: true,
      workspaceRead: true,
      workspaceSearch: true,
    };
    const fixedToolsText = "记忆与工具：工作台记忆 · 会话目标 · 工作区文件 · 工作区文本（固定开启）";
    const fixedToolsTip = "这四项由 Gemini 预设固定开启，不能关闭；保存后随预设写入，重启工作台生效。";

    function ensureSettingsCardStyle() {
      try {
        const documentRef = globalThis.window?.document;
        if (!documentRef?.head || documentRef.getElementById(settingsCardStyleId)) return;
        const style = documentRef.createElement("style");
        style.id = settingsCardStyleId;
        style.textContent = settingsCardCss;
        documentRef.head.appendChild(style);
      } catch {
        // 样式注入失败不阻断卡片：控件退回工作台默认外观，仍可编辑与保存。
      }
    }

    function SettingsCard() {
      const [loaded, setLoaded] = useState(null);
      const [busy, setBusy] = useState(false);
      const [error, setError] = useState("");
      const [readError, setReadError] = useState("");
      const [reloadKey, setReloadKey] = useState(0);
      useEffect(() => {
        let active = true;
        setReadError("");
        const invoke = window.__TAURI_INTERNALS__?.invoke;
        if (typeof invoke !== "function") {
          setReadError("桌面壳连接不可用，请在工作台重新打开设置后重试。");
          return undefined;
        }
        invoke("acp_get_preset").then((view) => {
          if (!active || !view) return;
          setLoaded({ view });
          setReadError("");
        }).catch((reason) => {
          if (active) setReadError(String(reason?.message ?? reason ?? "读取 Gemini 预设失败"));
        });
        return () => { active = false; };
      }, [reloadKey]);
      const retry = () => setReloadKey((value) => value + 1);
      if (!loaded) {
        if (!readError) return null;
        return e("div", { className: "xlink-antigravity-card", "data-antigravity-settings": "error" },
          e("span", { className: "xlink-antigravity-title" }, "Gemini · Antigravity"),
          e("p", { className: "xlink-antigravity-error", role: "alert" }, readError),
          e("div", { className: "xlink-antigravity-button-row" },
            e("button", {
              type: "button", className: "xlink-antigravity-btn", "data-antigravity-retry": true,
              onClick: retry,
            }, "重试读取")));
      }
      const { view } = loaded;
      const active = view.enabled === true;
      const save = async ({ recover = false } = {}) => {
        if (!active) {
          setError("Gemini 已在壳设置中关闭；重新开启并重启工作台后才能保存。");
          return;
        }
        const invoke = window.__TAURI_INTERNALS__?.invoke;
        if (typeof invoke !== "function") {
          setError("桌面壳连接不可用，请在工作台重新打开设置后重试。");
          return;
        }
        setBusy(true);
        setError("");
        try {
          // 壳设置可能在工作台卡片打开期间关闭 Gemini；保存前复核一次启用位，
          // 避免拿旧视图继续写配置并显示「已保存，重启后生效」。
          const current = await invoke("acp_get_preset");
          if (!current) throw new Error("读取 Gemini 预设失败");
          if (current.enabled !== true) {
            setLoaded({ view: current });
            setError("Gemini 已在壳设置中关闭；重新开启并重启工作台后才能保存。");
            return;
          }
          const next = await invoke("acp_save_preset", {
            preferences: { ...fixedTools },
            ...(recover ? { recover: true } : {}),
          });
          if (!next) throw new Error("保存后没有返回预设状态");
          setLoaded({ view: next });
          setReadError("");
        } catch (reason) {
          setError(String(reason?.message ?? reason ?? "保存 Gemini 预设失败"));
        } finally {
          setBusy(false);
        }
      };
      const retireLegacyRole = async () => {
        if (!active) return;
        const invoke = window.__TAURI_INTERNALS__?.invoke;
        if (typeof invoke !== "function") {
          setError("桌面壳连接不可用，请在工作台重新打开设置后重试。");
          return;
        }
        setBusy(true);
        setError("");
        try {
          // 与恢复保存一样先复核启用位：壳设置可能在卡片打开期间关闭 Gemini。
          const current = await invoke("acp_get_preset");
          if (!current) throw new Error("读取 Gemini 预设失败");
          if (current.enabled !== true) {
            setLoaded({ view: current });
            setError("Gemini 已在壳设置中关闭；重新开启并重启工作台后才能停用旧角色。");
            return;
          }
          const next = await invoke("acp_save_preset", {
            preferences: { ...fixedTools },
            retireLegacyRole: true,
          });
          if (!next) throw new Error("停用旧角色后没有返回预设状态");
          setLoaded({ view: next });
          setReadError("");
        } catch (reason) {
          setError(String(reason?.message ?? reason ?? "停用旧自定义角色失败"));
        } finally {
          setBusy(false);
        }
      };
      const applyText = active ? (applyStates[view.applyState] ?? "") : "";
      const follow = view.follow && typeof view.follow === "object" ? view.follow : {};
      const followName = typeof follow.presetName === "string" && follow.presetName
        ? follow.presetName
        : typeof follow.presetId === "string" ? follow.presetId : "";
      const personaSummary = typeof follow.personaSummary === "string" ? follow.personaSummary : "";
      const legacyRole = typeof view.legacyRole === "string" ? view.legacyRole : "";
      return e("div", { className: "xlink-antigravity-card", "data-antigravity-settings": "card" },
        e("span", { className: "xlink-antigravity-title" }, "Gemini · Antigravity"),
        active
          ? e("p", { className: "xlink-antigravity-hint" }, "角色跟随 DSH 当前预设；记忆与工具固定开启。")
          : e("p", { className: "xlink-antigravity-status", "data-antigravity-closed": true },
            "Gemini 已在壳设置中关闭；重新开启并重启工作台后才能修改。"),
        view.warning && e("p", { className: "xlink-antigravity-warning", role: "status" }, view.warning),
        readError && e("p", { className: "xlink-antigravity-error", role: "alert" }, readError),
        e("div", { className: "xlink-antigravity-follow", "data-antigravity-follow": true, role: "status" },
          e("span", { className: "xlink-antigravity-follow-name", "data-antigravity-follow-name": true },
            followName ? `角色跟随 DSH 预设：${followName}` : "角色跟随 DSH 当前预设"),
          e("span", { "data-antigravity-persona": true },
            follow.personaConfigured === true && personaSummary
              ? `人设摘要：${personaSummary}`
              : "当前预设未配置人设，使用默认行为")),
        legacyRole && e("div", { className: "xlink-antigravity-legacy", "data-antigravity-legacy-role": true },
          e("p", { className: "xlink-antigravity-warning", role: "status" },
            `旧自定义角色已停用，不再发送给 Gemini：${legacyRole}`),
          active && !view.recoverable && e("button", {
            type: "button", className: "xlink-antigravity-btn", disabled: busy,
            "data-antigravity-retire-role": true, onClick: () => void retireLegacyRole(),
          }, busy ? "处理中…" : "停用旧角色")),
        e("div", {
          className: "xlink-antigravity-fixed", role: "note", tabIndex: 0,
          "data-antigravity-fixed-tools": true,
          "aria-label": fixedToolsText + "。" + fixedToolsTip, title: fixedToolsTip,
        }, fixedToolsText),
        error && e("p", { className: "xlink-antigravity-error", role: "alert" }, error),
        applyText && e("div", { className: "xlink-antigravity-footer" },
          e("p", { className: "xlink-antigravity-status", role: "status" }, applyText)),
        view.recoverable && active && e("div", { className: "xlink-antigravity-recover" },
          e("p", { className: "xlink-antigravity-status" }, "预设文件损坏；保存会先把损坏的原件留在同目录。"),
          e("div", { className: "xlink-antigravity-button-row" },
            e("button", {
              type: "button", className: "xlink-antigravity-btn", disabled: busy,
              "data-antigravity-recover": true, onClick: () => void save({ recover: true }),
            }, busy ? "保存中…" : "保留损坏原件并保存"))),
        readError && e("div", { className: "xlink-antigravity-button-row" },
          e("button", {
            type: "button", className: "xlink-antigravity-btn", "data-antigravity-retry": true,
            onClick: retry,
          }, "重试读取")));
    }

    function SetupPane({ sessionId, parentSessionId, directory, dismiss, locked, blocks, onSelect }) {
      const [result, setResult] = useState(null);
      const [action, setAction] = useState({ name: "discover", revision: 0 });
      const [choosing, setChoosing] = useState(false);
      const [warning, setWarning] = useState("");
      useEffect(() => {
        const controller = new AbortController();
        const { signal } = controller;
        const release = blocks && holdSendBlock(blocks, sessionId, { reason: "正在准备 Antigravity…" });
        request(sessionId, { action: action.name, parentSessionId }, signal).then((data) => {
          if (!signal.aborted) setResult(data);
        }).catch((error) => {
          if (!signal.aborted) setResult({ error: error.message, code: error.code, confirmation: error.confirmation });
        }).finally(release);
        return () => {
          controller.abort();
          release?.();
        };
      }, [sessionId, parentSessionId, action]);
      const retry = (next) => {
        setResult(null);
        setAction((previous) => ({ name: next, revision: previous.revision + 1 }));
      };
      const answer = async (decision) => {
        setChoosing(true);
        try {
          const reply = await confirmation(sessionId, result.confirmation.id, decision);
          if (reply.warning) setWarning(reply.warning);
          if (decision === "cancel") {
            setResult({ error: "已取消确认", code: reply.projectRequired ? "project_required" : "consent_denied" });
          } else retry("discover");
        } catch (reason) {
          setResult({ error: String(reason?.message ?? reason) });
        } finally {
          setChoosing(false);
        }
      };
      const select = async (id) => {
        setChoosing(true);
        try {
          const selection = { provider: preset, model: id };
          if (onSelect) await onSelect(selection);
          else {
            const outcome = await directory.select(selection);
            if (!outcome?.ok) throw new Error(outcome?.error?.message || "无法选择 Gemini 模型");
          }
          setupChanges.dispatchEvent(new Event(sessionId));
          dismiss();
        } catch (error) {
          setResult({ ...result, error: error.message });
        } finally {
          setChoosing(false);
        }
      };
      const needsProject = result?.code === "project_required" || action.name === "project";
      return e("section", { style: { display: "grid", gap: 8, padding: 8, maxHeight: "min(50vh, 360px)", overflow: "auto" } },
        !result && e("span", { role: "status" }, "正在准备 Antigravity…"),
        warning && e("span", { role: "status" }, warning),
        result?.confirmation && e(SetupConfirmation, { pending: result.confirmation, onDecision: answer, busy: choosing }),
        result?.error && !result.confirmation && e("span", { role: "alert" }, result.error),
        result?.code === "needs_login" && e(LoginRecovery, { busy: choosing, onRetry: () => retry("discover") }),
        result?.code === "cli_missing" && e("span", null, "已安装在自定义位置时，请到 XLink 设置 → 工作台 → Gemini · Antigravity → 选择 CLI。"),
        result?.code === "cli_missing" && e("a", {
          href: "https://antigravity.google/docs/getting-started?tab=cli", target: "_blank", rel: "noreferrer",
        }, "查看官方安装说明"),
        result?.error && !result.confirmation && result.code !== "needs_login" && e(Button, {
          type: "button", size: "sm", variant: "outline",
          onClick: () => retry(needsProject ? "project" : "discover"),
        }, needsProject ? "选择项目目录" : "重试加载模型"),
        result?.models?.map(({ id, name }) => e(Button, {
          key: id, type: "button", size: "sm", disabled: locked || choosing,
          style: { justifyContent: "start" },
          onClick: () => void select(id),
        }, name || id)));
    }

    function SetupFallback({ needed, locked, ...props }) {
      const [open, setOpen] = useState(false);
      if (!open && !needed) return null;
      return open
        ? e("dialog", {
          ref: (node) => { if (node && !node.open) node.showModal(); },
          onClose: () => setOpen(false),
          "aria-label": setupPane.title,
          style: { padding: 12, color: "var(--dsw-alias-label-primary)", background: "var(--dsw-alias-menu-background, Canvas)",
            border: "1px solid var(--dsw-alias-border-secondary)", borderRadius: 12 },
        },
        e(SetupPane, { ...props, locked, dismiss: () => setOpen(false) }),
        e(Button, { type: "button", size: "sm", onClick: () => setOpen(false) }, "返回会话"))
        : e(Button, { type: "button", size: "sm", variant: "toolbar", disabled: locked, onClick: () => setOpen(true) }, "加载 Gemini 模型");
    }

    function EmptyModelFallback({ directory, useProjection, sessionId, ...props }) {
      const { groups, status } = useSyncExternalStore(directory.store.subscribe, directory.store.getSnapshot);
      const geminiPreset = useProjection("agentPreset", (value) => value === preset);
      const hasGemini = groups.some(({ id, models }) => id === preset && models.length > 0);
      useEffect(() => { void directory.load(); }, [directory]);
      useEffect(() => {
        if (!sessionId || hasGemini) return;
        const controller = new AbortController();
        const discover = () => {
          // The same project and CLI consent checks apply to background discovery.
          void request(sessionId, { action: "discover", automatic: true }, controller.signal).catch(() => {});
        };
        discover();
        window.addEventListener?.("focus", discover);
        return () => {
          window.removeEventListener?.("focus", discover);
          controller.abort();
        };
      }, [sessionId, geminiPreset, hasGemini]);
      const needed = status !== "idle" && status !== "loading"
        && !groups.some(({ id, models }) => (!geminiPreset || id === preset) && models.length);
      return e(SetupFallback, { ...props, sessionId, directory, needed });
    }
    const fullAccessMode = "full-access";
    const labels = { "default": "请求批准", "accept-edits": "接受编辑",
      [fullAccessMode]: "完全访问", "auto": "自动审查", "plan": "计划" };
    const modeName = (item) => labels[item.id] ?? item.name ?? item.id;
    const interruptedModeCheck = (reason) => reason?.name === "AbortError"
      || reason?.code === "stopping" || reason?.code === "session_in_use";
    const modeIcons = {
      "default": [PermissionIconReadOnlyMedium, PermissionIconReadOnlyRegular],
      "plan": [PermissionIconReadOnlyMedium, PermissionIconReadOnlyRegular],
      "accept-edits": [PermissionIconWorkspaceWriteMedium, PermissionIconWorkspaceWriteRegular],
      "auto": [PermissionIconAutoReviewMedium, PermissionIconAutoReviewRegular],
      [fullAccessMode]: [PermissionIconFullAccessMedium, PermissionIconFullAccessRegular],
    };

    function ToolbarMenu({ label, accessibleLabel, icon, items, selectedId, disabled, onSelect }) {
      const [open, setOpen] = useState(false);
      useEffect(() => { if (disabled) setOpen(false); }, [disabled]);
      return e(Menu, {
        open: open && !disabled, side: "top", portal: true, items, selectedId,
        onClose: () => setOpen(false),
        onSelect: (id) => {
          setOpen(false);
          if (id !== selectedId) return onSelect(id);
        },
        anchor: e(Button, {
          size: "sm", disabled, icon, "aria-label": accessibleLabel,
          "aria-haspopup": "menu", "aria-expanded": open && !disabled,
          style: { color: "var(--dsw-alias-label-secondary)", fontSize: 13, fontWeight: 500 },
          onClick: () => setOpen((value) => !value),
        }, label, e(IconChevronDownOutlineRegular, { "aria-hidden": true })),
      });
    }

    function ModePicker({ sessionId, useProjection, useSession, blocks }) {
      const provider = useProjection("modelSelection", (state) => (state?.next ?? state?.lastUsed)?.provider);
      if (provider !== preset) return null;
      return e(ModeSelect, { key: sessionId, sessionId, useSession, blocks });
    }

    function formatTokens(value, t) {
      const amount = Number(value) || 0;
      const scaled = (number) => {
        const rounded = Math.round(number * 10) / 10;
        return rounded >= 100 ? String(Math.round(rounded)) : rounded.toFixed(1);
      };
      if (amount < 1_000) return String(amount);
      if (amount < 1_000_000) return t("number.thousand", { value: scaled(amount / 1_000) });
      if (amount < 1_000_000_000) return t("number.million", { value: scaled(amount / 1_000_000) });
      return t("number.billion", { value: scaled(amount / 1_000_000_000) });
    }

    function cacheHitPercent(read, prompt, places = 0) {
      if (read === undefined || prompt === 0) return null;
      if (read === prompt) return "100";
      // Round the exact ratio, increasing precision only when a partial hit would display as 100%.
      const denominator = BigInt(prompt);
      const numerator = BigInt(read) * 200n;
      let scale = 10n ** BigInt(places);
      let units;
      for (;;) {
        units = (numerator * scale + denominator) / (2n * denominator);
        if (units < 100n * scale) break;
        scale *= 10n;
        places++;
      }
      if (!places) return String(units);
      const fraction = String(units % scale).padStart(places, "0").replace(/0+$/, "");
      return String(units / scale) + (fraction ? "." + fraction : "");
    }

    function formatDuration(ms, t) {
      const seconds = ms / 1_000;
      if (seconds < 60) return t("duration.compactSeconds", { seconds: Math.round(seconds * 10) / 10 });
      const whole = Math.round(seconds);
      return t("duration.compactMinutes", { minutes: Math.floor(whole / 60), seconds: whole % 60 });
    }

    function fallbackCounts(nodes) {
      if (!Array.isArray(nodes)) return { turns: 0, steps: 0 };
      const turns = new Set();
      let steps = 0;
      for (const node of nodes) {
        if (node?.kind !== "assistant") continue;
        turns.add(node.turn);
        steps += 1;
      }
      return { turns: turns.size, steps };
    }

    function StatSection(section) {
      const row = section.rows;
      return e("section", { "data-antigravity-stats-section": section.key },
        e("div", { style: { display: "flex", justifyContent: "space-between", gap: 16, marginBottom: 8,
          color: "var(--dsw-alias-label-primary)", fontWeight: 500 } },
        e("span", { style: { display: "inline-flex", alignItems: "center", gap: 6, minWidth: 0 } },
          section.icon, section.title),
        section.value != null && e("span", { style: { fontVariantNumeric: "tabular-nums" } }, section.value)),
        e("div", { "aria-hidden": true, style: { marginBottom: 10, borderTop: "0.5px solid var(--dsw-alias-border-l2)" } }),
        row.length > 0 && e("dl", { style: { display: "grid", gridTemplateColumns: "minmax(76px, auto) minmax(0, 1fr)",
          gap: "6px 16px", margin: 0, color: "var(--dsw-alias-label-tertiary)" } },
        ...row.flatMap(([key, label, reading]) => [
          e("dt", { key: key + "-label", style: { minWidth: 0, margin: 0 } }, label),
          e("dd", { key, style: { minWidth: 0, margin: 0, color: "var(--dsw-alias-label-secondary)",
            fontVariantNumeric: "tabular-nums", textAlign: "right" } }, reading),
        ])));
    }

    function reading(first, second) {
      if (second == null) return { label: first, text: first };
      return {
        label: [
          first,
          e("span", { key: "sep", className: "xlink-antigravity-stat__sep", "aria-hidden": true }, "·"),
          second,
        ],
        text: first + " · " + second,
      };
    }

    function StatPill({ kind, accessible, label, icon, sections, useDocumentPortal, interactive = true }) {
      const [open, setOpen] = useState(false);
      const root = useRef(null);
      const trigger = useRef(null);
      const panel = useRef(null);
      const id = "xlink-agy-stat-" + useId().replace(/[^\w-]/g, "");
      const Portal = useDocumentPortal();
      // 上下文面板沿用 DSH 内核的窄面板（264px / 12px 内边距），统计详情用 440px。
      const dialogWidth = kind === "context" ? 264 : 440;
      useDismissOnOutsidePointer(root, open, setOpen, panel);
      useEffect(() => {
        if (!open) return;
        const element = root.current;
        const button = trigger.current;
        const doc = element?.ownerDocument;
        if (!doc) return;
        // 与 DSH 统计对话框同一套贴合约束：浮层底边距触发按钮顶部 8px，
        // 左缘优先对齐，右侧放不下时改右缘，并始终夹在 12px 视口边距内。
        const place = () => {
          const view = button?.ownerDocument?.defaultView;
          if (!panel.current || !button || !view) return;
          const rect = button.getBoundingClientRect();
          const margin = 12;
          const gap = 8;
          const width = Math.min(dialogWidth, Math.max(0, view.innerWidth - margin * 2));
          let left = rect.left;
          if (left + width > view.innerWidth - margin) left = rect.right - width;
          left = Math.max(margin, Math.min(left, Math.max(margin, view.innerWidth - width - margin)));
          panel.current.style.width = width + "px";
          panel.current.style.left = left + "px";
          panel.current.style.bottom = Math.max(margin, view.innerHeight - rect.top + gap) + "px";
          panel.current.style.maxHeight = Math.max(0, rect.top - gap - margin) + "px";
          panel.current.style.visibility = "visible";
        };
        place();
        panel.current?.focus({ preventScroll: true });
        const view = button?.ownerDocument?.defaultView;
        view?.addEventListener("resize", place);
        const resize = typeof ResizeObserver === "function" && button ? new ResizeObserver(place) : null;
        resize?.observe(button);
        const closeOutside = (event) => {
          if (!root.current?.contains(event.target) && !panel.current?.contains(event.target)) setOpen(false);
        };
        doc.addEventListener("click", closeOutside, true);
        return () => {
          resize?.disconnect();
          view?.removeEventListener("resize", place);
          doc.removeEventListener("click", closeOutside, true);
        };
      }, [open]);

      const content = [
        e("span", { key: "icon", className: "xlink-antigravity-stat__icon", "aria-hidden": true }, icon),
        e("span", { key: "label", className: "xlink-antigravity-stat__label" }, label),
      ];
      if (!interactive) {
        return e("span", { className: "xlink-antigravity-stats" },
          e(Tooltip, { label: accessible, side: "top", portal: true, delayMs: 200, onlyWhenClipped: true },
            e("span", { className: "xlink-antigravity-stat xlink-antigravity-stat--plain", "data-antigravity-stats": kind }, content)));
      }
      return e("span", { ref: root, className: "xlink-antigravity-stats" },
        e(Tooltip, { label: accessible, side: "top", portal: true, delayMs: 200, onlyWhenClipped: true, disabled: open },
          e("button", {
            ref: trigger, type: "button", className: "xlink-antigravity-stat", "data-antigravity-stats": kind,
            "aria-label": accessible, "aria-haspopup": "dialog", "aria-expanded": open,
            "aria-controls": open ? id : undefined, onClick: () => setOpen(!open),
          }, content)),
        open && e(Portal, { onKeyDownCapture: (event) => {
          if (event.key !== "Escape") return;
          event.preventDefault();
          event.stopPropagation();
          setOpen(false);
          trigger.current?.focus();
        } },
        e("div", {
          id, ref: panel, role: "dialog", tabIndex: -1,
          "aria-label": sections[0]?.title ?? accessible, "data-antigravity-stats-detail": kind,
          style: {
            position: "fixed", zIndex: 1100, visibility: "hidden",
            left: 12, bottom: 8, height: "fit-content", width: "min(" + dialogWidth + "px, calc(100vw - 24px))",
            maxHeight: "calc(100dvh - 24px)",
            boxSizing: "border-box", padding: kind === "context" ? 12 : 16, borderRadius: "var(--dsw-radius-lg)", overflow: "auto",
            background: "var(--dsw-specific-menu)", backdropFilter: "var(--dsw-menu-backdrop-filter)",
            boxShadow: "var(--dsw-elevation-prominent)", color: "var(--dsw-alias-label-secondary)",
            fontSize: 12, lineHeight: kind === "context" ? "20px" : "18px", fontVariantNumeric: "tabular-nums", cursor: "default",
          },
        },
        ...sections.map((section, index) => e("div", {
          key: section.key, style: index === 0 ? undefined : { marginTop: 16 },
        }, StatSection(section))))));
    }

    const emptyChat = () => undefined;

    function statsMode(usePerformanceUsage) {
      return (usePerformanceUsage ?? (() => "detailed"))((value) => value);
    }

    function StatsActivity(props) {
      const { sessionId, useProjection, useChat = emptyChat, useDocumentPortal, t, usePerformanceUsage, fallback } = props;
      const model = useProjection("modelSelection", (state) => state?.next ?? state?.lastUsed);
      const meter = useProjection("antigravityUsage", (value) => value);
      const projected = useProjection("sessionStats", (value) => value);
      const nodes = useChat((snapshot) => snapshot?.legacy?.nodes);
      const mode = statsMode(usePerformanceUsage);
      if (model?.provider !== preset) {
        const native = fallback?.();
        return native ? e(native, props) : null;
      }
      const counts = projected?.steps > 0
        ? t("stats.counts", { turns: projected.turns, steps: projected.steps })
        : (() => {
          const folded = fallbackCounts(nodes);
          return folded.steps > 0 ? t("stats.counts", { turns: folded.turns, steps: folded.steps }) : null;
        })();
      const speed = meter?.decodeMs > 0 && Number.isFinite(meter?.decodeTokens)
        ? Math.max(0, meter.decodeTokens / (meter.decodeMs / 1_000)) : null;
      const speedText = speed === null ? null
        : t("message.tokensPerSecond", { tps: speed >= 10 ? Math.round(speed) : Math.round(speed * 10) / 10 });
      const icon = e(IconGaugeOutlineRegular);
      const key = sessionId + ":" + model.model;
      if (mode === "compact") {
        if (speedText === null) return null;
        const view = reading(speedText, null);
        return e(StatPill, { key, kind: "activity", accessible: view.text, label: view.label, icon, interactive: false });
      }
      if (counts === null) return null;
      const view = reading(counts, speedText);
      const rows = [];
      const llmMs = Number(projected?.llmMs) || 0;
      const toolMs = Number(projected?.toolMs) || 0;
      const ttftSteps = Number(projected?.ttftSteps) || 0;
      const ttftMs = Number(projected?.ttftMs) || 0;
      if (llmMs > 0) rows.push(["llmTime", t("stats.dialog.llmTime"), formatDuration(llmMs, t)]);
      if (toolMs > 0) rows.push(["toolTime", t("stats.dialog.toolTime"), formatDuration(toolMs, t)]);
      if (ttftSteps > 0) rows.push(["ttft", t("stats.dialog.ttft"), formatDuration(ttftMs / ttftSteps, t)]);
      if (speedText !== null) rows.push(["speed", t("stats.dialog.speed"), speedText]);
      if (rows.length === 0 || !useDocumentPortal) {
        return e(StatPill, { key, kind: "activity", accessible: view.text, label: view.label, icon, interactive: false });
      }
      return e(StatPill, {
        key, kind: "activity", accessible: view.text, label: view.label, icon, useDocumentPortal,
        sections: [{ key: "stats", icon, title: t("stats.dialog.title"), value: counts, rows }],
      });
    }

    function StatsUsage(props) {
      const { sessionId, useProjection, useDocumentPortal, t, usePerformanceUsage, fallback } = props;
      const model = useProjection("modelSelection", (state) => state?.next ?? state?.lastUsed);
      const meter = useProjection("antigravityUsage", (value) => value);
      const mode = statsMode(usePerformanceUsage);
      if (model?.provider !== preset) {
        const native = fallback?.();
        return native ? e(native, props) : null;
      }
      const totals = meter?.totals ?? {};
      const input = Number(totals.inputTokens) || 0;
      const cacheRead = totals.cacheReadTokens;
      const cacheWrite = Number(totals.cacheWriteTokens) || 0;
      const output = Number(totals.outputTokens) || 0;
      const billed = input + (cacheRead ?? 0) + cacheWrite;
      const total = billed + output;
      const cache = cacheHitPercent(cacheRead, billed);
      const cacheText = cache === null ? null : t("stats.cacheHit", { percent: cache });
      const totalText = total > 0 ? t("message.turnUsage.count", { count: formatTokens(total, t) }) : null;
      const icon = e(IconDatabaseOutlineRegular);
      const key = sessionId + ":" + model.model;
      if (mode === "compact") {
        if (cacheText === null) return null;
        const view = reading(cacheText, null);
        return e(StatPill, { key, kind: "usage", accessible: view.text, label: view.label, icon, interactive: false });
      }
      if (totalText === null) return null;
      const view = reading(totalText, cacheText);
      const token = (number) => t("message.turnUsage.count", { count: formatTokens(number, t) });
      const rows = [];
      if (cache !== null) rows.push(["cacheHit", t("message.turnUsage.cacheHit"), cacheHitPercent(cacheRead, billed, 1) + "%"]);
      rows.push(["input", t("message.turnUsage.input"), token(input)]);
      if (cacheRead !== undefined) rows.push(["cacheRead", t("message.turnUsage.cacheRead"), token(cacheRead)]);
      if (cacheWrite > 0) rows.push(["cacheWrite", t("message.turnUsage.cacheWrite"), token(cacheWrite)]);
      const reasoning = totals.reasoningTokens !== undefined && totals.reasoningTokens <= output
        ? t("message.turnUsage.reasoning", { tokens: formatTokens(totals.reasoningTokens, t) }) : "";
      rows.push(["output", t("message.turnUsage.output"), token(output) + reasoning]);
      if (!useDocumentPortal) {
        return e(StatPill, { key, kind: "usage", accessible: view.text, label: view.label, icon, interactive: false });
      }
      return e(StatPill, {
        key, kind: "usage", accessible: view.text, label: view.label, icon, useDocumentPortal,
        sections: [{ key: "usage", icon, title: t("stats.dialog.usageTitle"), value: totalText, rows }],
      });
    }

    function StatsContext({ sessionId, useProjection, useDocumentPortal, t, conversationText }) {
      const model = useProjection("modelSelection", (state) => state?.next ?? state?.lastUsed);
      const meter = useProjection("antigravityUsage", (value) => value);
      const pressure = useProjection("contextPressure", (value) => value);
      if (model?.provider !== preset) return null;
      const last = meter?.last;
      const used = Number(last?.used);
      const size = Number(last?.contextWindow);
      if (!Number.isFinite(used) || !Number.isFinite(size) || size <= 0) return null;
      const pressureUsed = pressure?.projectedTokens ?? pressure?.pressureTokens;
      if (Number.isFinite(pressureUsed) && Number.isFinite(pressure?.contextWindow) && pressure.contextWindow > 0) return null;
      const percent = Math.min(100, Math.round(used / size * 100));
      const readingText = percent + "%";
      const circumference = 2 * Math.PI * 5.5;
      const ring = e("svg", { viewBox: "0 0 14 14", width: 14, height: 14, "aria-hidden": true },
        e("circle", { className: "xlink-antigravity-stat__ring-track", cx: 7, cy: 7, r: 5.5 }),
        e("circle", { className: "xlink-antigravity-stat__ring-fill", cx: 7, cy: 7, r: 5.5,
          strokeDasharray: (circumference * percent / 100) + " " + circumference, transform: "rotate(-90 7 7)" }));
      const accessible = conversationText("context.aria", { percent: readingText });
      const title = conversationText("context.used");
      const figures = percent + "% · " + formatTokens(used, t) + " / " + formatTokens(size, t);
      if (!useDocumentPortal) {
        return e(StatPill, { key: sessionId, kind: "context", accessible, label: readingText, icon: ring, interactive: false });
      }
      return e(StatPill, {
        key: sessionId, kind: "context", accessible, label: readingText, icon: ring, useDocumentPortal,
        sections: [{ key: "context", title, value: figures, rows: [] }],
      });
    }

    function ModeSelect({ sessionId, useSession, useProjection, blocks, locked, onAccessReady, sideComposer }) {
      const running = useSession((state) => state.running || state.pendingSubmissions.length > 0);
      const removed = useSession((state) => state.removed);
      const store = blocks.storeFor(sessionId);
      const blocked = useSyncExternalStore(store.subscribe, store.getSnapshot);
      const [catalog, setCatalog] = useState(null);
      const [error, setError] = useState("");
      const [saving, setSaving] = useState(false);
      const [failure, setFailure] = useState(null);
      const [revision, setRevision] = useState(0);
      const [checking, setChecking] = useState(true);
      const [risk, setRisk] = useState(null);
      const [acknowledged, setAcknowledged] = useState(false);
      const send = (payload, signal) => request(sessionId, payload, signal);
      const retry = () => {
        setChecking(true);
        setFailure(null);
        setRevision((value) => value + 1);
      };
      const publishCatalog = (data) => setupChanges.dispatchEvent(new CustomEvent(sessionId, { detail: data }));
      useEffect(() => {
        if (running) {
          setChecking(false);
          return;
        }
        setChecking(true);
        setFailure(null);
        const controller = new AbortController();
        const { signal } = controller;
        const release = holdSendBlock(blocks, sessionId, { reason: "请先完成 Antigravity 连接检查" });
        const onSetupChange = ({ detail }) => {
          if (!detail) { retry(); return; }
          controller.abort();
          setCatalog(detail);
          setFailure(null);
          setChecking(false);
          release();
          onAccessReady?.();
        };
        setupChanges.addEventListener(sessionId, onSetupChange);
        Promise.resolve(pendingSaves.get(sessionId)).catch(() => {}).then(() => {
          if (signal.aborted) return;
          return send({ action: "modes" }, signal);
        }).then((data) => {
          if (!signal.aborted) publishCatalog(data);
        }).catch((reason) => {
          if (signal.aborted) return;
          const aborted = reason?.name === "AbortError";
          if (catalog && interruptedModeCheck(reason)) release();
          if (!aborted) setFailure(reason);
          else if (!catalog) setFailure({ message: "Gemini 权限读取已中止，请重试连接。" });
        }).finally(() => {
          if (!signal.aborted) setChecking(false);
        });
        return () => {
          setupChanges.removeEventListener(sessionId, onSetupChange);
          controller.abort();
          release();
        };
      }, [sessionId, revision, running, onAccessReady]);
      const checkAccess = async (action) => {
        setSaving(true);
        try {
          const data = await send({ action });
          if (action === "project") retry();
          else publishCatalog(data);
        } catch (reason) {
          if (action === "new_binding" && reason.code === "rebind_not_needed") retry();
          else setFailure(Object.assign(reason, { action }));
        } finally {
          setSaving(false);
        }
      };
      const resolveSetup = async (decision) => {
        setSaving(true);
        const action = failure.action;
        try {
          const reply = await confirmation(sessionId, failure.confirmation.id, decision);
          if (reply.warning) setError(reply.warning);
          if (decision === "cancel") {
            setFailure({ message: "已取消确认", code: reply.projectRequired ? "project_required" : undefined,
              action });
          } else if (action === "recover" || action === "new_binding") {
            await checkAccess(action);
          } else retry();
        } catch (reason) {
          setFailure({ message: String(reason?.message ?? reason), action });
        } finally {
          setSaving(false);
        }
      };
      const change = async (next) => {
        const release = holdSendBlock(blocks, sessionId, { reason: "正在切换 Gemini 模式…" });
        setSaving(true);
        setError("");
        const request = send({ action: "set", mode: next });
        pendingSaves.set(sessionId, request);
        try {
          setCatalog(await request);
          setFailure(null);
        } catch (reason) {
          if (next === fullAccessMode && reason.confirmation?.kind === "full_access") {
            setAcknowledged(false);
            setRisk(reason.confirmation);
          } else setError(reason?.message ?? "无法切换模式");
        } finally {
          pendingSaves.delete(sessionId);
          release();
          setSaving(false);
        }
      };
      const resolveRisk = async (allow) => {
        if (saving || (allow && (!acknowledged || running || removed))) return;
        const release = holdSendBlock(blocks, sessionId, { reason: "正在切换 Gemini 模式…" });
        setSaving(true);
        try {
          await confirmation(sessionId, risk.id, allow ? "full_access" : "cancel");
          if (allow) {
            setCatalog((data) => ({ ...data, mode: fullAccessMode }));
            await checkAccess("recover");
          }
        } catch (reason) {
          setError(reason?.message ?? "无法切换模式");
        } finally {
          setRisk(null);
          release();
          setSaving(false);
        }
      };
      const runCommand = async (command) => {
        setError("");
        try {
          await send({ action: "run", command });
        } catch (reason) {
          setError(reason?.message ?? "无法运行命令");
        }
      };
      const caption = { color: "var(--dsw-alias-label-secondary, #8a8f98)" };
      const { modes = [], mode = "", currentMode = "", commands = [] } = catalog ?? {};
      const availableModes = modes.filter(({ id }) => id === "default" || id === "accept-edits" || id === "auto" || id === "plan");
      if (availableModes.some(({ id }) => id === "default")) availableModes.push({ id: fullAccessMode });
      let effectiveMode = mode || currentMode;
      if (effectiveMode === "plan" && !availableModes.some(({ id }) => id === "plan")) {
        effectiveMode = currentMode === "plan" ? "" : currentMode;
      }
      const activeMode = availableModes.find(({ id }) => id === effectiveMode);
      const currentLabel = activeMode ? modeName(activeMode) : labels[effectiveMode] ?? effectiveMode;
      const TriggerIcon = modeIcons[effectiveMode]?.[0] ?? PermissionIconReadOnlyMedium;
      const controlsDisabled = removed || running || saving || checking
        || Boolean(failure && !(catalog && interruptedModeCheck(failure)));
      const needsProject = failure?.code === "project_required" || failure?.action === "project";
      return e("span", {
        style: { display: "inline-flex", alignItems: "center", gap: 10 },
        title: "Antigravity CLI 模式与命令",
      },
        availableModes.length > 0 && e(ToolbarMenu, {
          label: currentLabel || "权限", accessibleLabel: currentLabel ? `Gemini 权限：${currentLabel}` : "Gemini 权限",
          icon: e(TriggerIcon), selectedId: effectiveMode, onSelect: change,
          disabled: controlsDisabled || (locked && !blocked?.[draftLimitBlock]),
          items: availableModes.map((item) => {
            const Icon = modeIcons[item.id]?.[1];
            return { id: item.id, label: modeName(item), icon: Icon && e(Icon) };
          }),
        }),
        commands.length > 0 && e(ToolbarMenu, {
          label: "命令", accessibleLabel: "Gemini 命令", disabled: controlsDisabled || locked, onSelect: runCommand,
          items: commands.map(({ name, description }) => ({ id: name, label: e("span", { title: description }, `/${name}`) })),
        }),
        !catalog && !error && !failure && e("span", { role: "status", style: caption }, "正在读取 Gemini 权限…"),
        catalog && !availableModes.length && !failure && e("span", { style: caption }, "Gemini 权限由 CLI 管理"),
        saving && !failure && e("span", { role: "status", style: caption }, "正在切换 Gemini 模式…"),
        risk && e(RiskConfirmation, {
          open: true, title: "确认启用 Gemini 完全访问？",
          description: "启用后，Antigravity 会在此会话中关闭 CLI 沙箱并跳过工具审批，可直接执行命令和读写项目外文件。请仅在信任任务和工作区时启用。",
          acknowledgeLabel: "我已了解风险，并愿意继续",
          cancelLabel: "取消", closeLabel: "关闭", confirmLabel: "启用完全访问",
          acknowledged, disabled: controlsDisabled,
          onAcknowledgedChange: setAcknowledged,
          onCancel: () => void resolveRisk(false),
          onConfirm: () => void resolveRisk(true),
        }),
        failure?.confirmation && e(SetupConfirmation, { pending: failure.confirmation, busy: saving, onDecision: resolveSetup }),
        failure && !failure.confirmation && e("span", { role: "alert" }, failure.message),
        failure && !failure.confirmation && !["needs_login", "project_changed", "session_promoted", "promotion_conflict"].includes(failure.code) && e(Button, {
          type: "button", size: "sm", disabled: saving || running,
          onClick: ["binding_missing", "resume_failed"].includes(failure.code) ? () => checkAccess("new_binding")
            : needsProject ? () => checkAccess("project")
              : ["recover", "new_binding"].includes(failure.action) ? () => checkAccess(failure.action) : retry,
        }, ["binding_missing", "resume_failed"].includes(failure.code) ? "以新 Gemini 会话继续（仅发送本轮）" : needsProject ? "选择项目目录" : "重试连接"),
        failure?.code === "needs_login" && e(LoginRecovery, { busy: saving || running,
          onRetry: () => checkAccess(failure.action === "new_binding" ? "new_binding" : "recover") }),
        error && e("span", { role: "alert", style: { color: "#e5484d", fontSize: 11 } }, error));
    }

    return {
      inject: ["slots", "conversation", "modelDirectories", "locale", "sessions", "uiConversation"],
      apply(ctx) {
        const blocks = ctx.conversation.blocks;
        const sessionList = ctx.sessions?.list ?? emptySessionList;
        const register = (name, entry, component) => {
          ctx.effect(() => ctx.slots.inject(name, () => ctx.slots.register({ name, ...entry }, component)));
        };
        ensureSettingsCardStyle();
        // 工作台「设置 → 模型」页尾：key 用插件 settingsNs，和 openai-oauth 的
        // 账户卡同一条页尾列表；角色 / 工具配置只在这里维护。
        register("settings.models.footer", { id: preset }, SettingsCard);
        if (ctx.uiConversation) {
          ctx.effect(() => ctx.uiConversation.events.register(toolDefinition));
          register("conversation.chat.node", { key: toolKind }, AntigravityToolView);
        }
        const permission = "conversation.input.permission";
        if (ctx.slots.entries) {
          const nativeEntry = () => ctx.slots.entries(permission).find((entry) => entry.component !== PermissionControl);
          function PermissionControl(props) {
            const provider = props.useProjection("modelSelection", (state) => (state?.next ?? state?.lastUsed)?.provider);
            const readOnly = props.useProjection("permissions", (state) => state?.currentValue === "read-only");
            const native = useSyncExternalStore((listener) => ctx.slots.subscribe(permission, listener), nativeEntry);
            const side = useSyncExternalStore(sessionList.subscribe, () => sessionList.getSnapshot()?.byId?.[props.sessionId]?.origin === "side");
            // The side composer renders this slot itself. Its hidden InputBar must not hold a second check block.
            if (side && !props.sideComposer) return null;
            if (provider === preset && props.sessionId && !readOnly) {
              return e(ModeSelect, { ...props, key: props.sessionId, blocks });
            }
            const face = native?.inject?.(props.sessionId);
            const catalog = face?.hooks?.permissionCatalog;
            if (!catalog || !face.select) return null;
            return e(native.component, { ...props, select: face.select, t: ctx.locale.bind(native.locale),
              usePermissionCatalog: (select) => useSyncExternalStore(catalog.subscribe, () => select(catalog.getSnapshot())) });
          }
          register(permission, { id: preset, priority: -1 }, PermissionControl);
        } else {
          register("conversation.input.right", { id: preset }, (props) => e(ModePicker, { ...props, blocks }));
        }
        if (window.__TAURI_INTERNALS__?.invoke) {
          // The side-chat composer occupies the same dock as the approval card.
          register("conversation.input.dock", { id: preset, order: -1 }, (props) => e(ApprovalDock, { ...props, key: props.sessionId }));
        }
        if (ctx.conversation.serializeDraftAttachments) {
          const conversation = ctx.conversation;
          register("conversation.input.dock", { id: `${preset}-draft-limits` }, (props) =>
            e(DraftLimits, { ...props, key: props.sessionId, conversation }));
        }
        register("conversation.input.dock", { id: `${preset}-history-switch` }, ({ sessionId, useProjection }) => {
          const switching = useProjection("modelSelection", (state) => state?.next?.provider === preset
            && Boolean(state.lastUsed?.provider) && state.lastUsed.provider !== preset);
          const side = useSyncExternalStore(sessionList.subscribe, () => sessionList.getSnapshot()?.byId?.[sessionId]?.origin === "side");
          return switching && !side && e("div", { role: "status", style: { padding: "4px 8px" } }, "本轮发送当前消息，可引用前文");
        });
        const statsText = ctx.locale.bind("chat");
        const contextText = ctx.locale.bind("conversation");
        // 与 DSH 内核同 id / order 替换原生统计入口：activity、usage 各自独立，
        // 再加一个上下文入口；其他提供方原样交还原生组件。
        const statEntries = () => ctx.slots.entries?.("conversation.composer.dock") ?? [];
        const nativeStatEntry = (id) => statEntries().find((entry) =>
          entry.options.id === id && entry.component !== StatsEntryActivity && entry.component !== StatsEntryUsage);
        function StatsEntryActivity(props) {
          return e(StatsActivity, { ...props, t: statsText,
            fallback: () => nativeStatEntry("activity")?.component });
        }
        function StatsEntryUsage(props) {
          return e(StatsUsage, { ...props, t: statsText, fallback: () => nativeStatEntry("usage")?.component });
        }
        function StatsEntryContext(props) {
          return e(StatsContext, { ...props, t: statsText, conversationText: contextText });
        }
        const statInject = (id) => (...args) => nativeStatEntry(id)?.inject?.(...args) ?? {};
        register("conversation.composer.dock", {
          id: "activity", order: 0, priority: -1, inject: statInject("activity"),
        }, StatsEntryActivity);
        register("conversation.composer.dock", {
          id: "usage", order: 1, priority: -1, inject: statInject("usage"),
        }, StatsEntryUsage);
        register("conversation.composer.dock", { id: preset + "-context", order: 2 }, StatsEntryContext);
        register("xlink.side-chat.gemini-setup", {}, SetupFallback);
        if (ctx.modelDirectories) {
          const directoryFor = (sessionId) => ctx.modelDirectories.directoryFor(sessionId);
          function ModelOptionsFallback({ sessionId, locked, openPane }) {
            const directory = directoryFor(sessionId);
            const snapshot = useSyncExternalStore(directory.store.subscribe, directory.store.getSnapshot);
            useEffect(() => { void directory.load?.(); }, [directory]);
            const hasGemini = (snapshot?.groups ?? []).some(({ id, models }) => id === preset && models.length > 0);
            if (hasGemini) return null;
            return e(Button, { type: "button", role: "menuitem", size: "sm", variant: "ghost", disabled: locked,
              "data-model-menu-pane": preset, onClick: () => openPane(setupPane) }, "加载 Gemini 模型");
          }
          register("conversation.input.model.options", { id: preset }, ModelOptionsFallback);
          register("conversation.input.model.pane", { key: preset }, (props) =>
            e(SetupPane, { ...props, key: props.sessionId, directory: directoryFor(props.sessionId), blocks }));
          register("conversation.input.left", { id: preset }, ({ sessionId, useProjection }) =>
            e(EmptyModelFallback, { key: sessionId, sessionId, useProjection, directory: directoryFor(sessionId), blocks }));
        }
      },
    };
  },
});
