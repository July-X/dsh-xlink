/**
 * DSH 工作台里的 OpenAI API Key 切换器。
 *
 * 组织、对话 Key、Admin key 与账单都在 dsh-xlink 管理面板维护；这一页只做
 * 一件事：选择哪把已绑定的 Key 生效。这样内核设置页不会长出第二套管理表单，
 * 也不必把完整 Key 送进设置弹窗。
 *
 * 所有声明都在 factory 闭包里：client-hmr 会重新求值本束，顶层 const 第二次
 * 会直接炸掉整条 entry。
 */
window.__ModuleLoader__.load({
  id: "xlink-openai-keys",
  factory(require) {
    const React = require("react");
    const e = React.createElement;
    const { useEffect, useRef, useState } = React;
    const ROUTE = "/api/xlink-openai-keys";

    const L = {
      nav: "OpenAI API Key",
      title: "OpenAI API Key",
      intro: "组织和 Key 在 dsh-xlink 管理面板里维护；这里只切换当前生效的 Key。",
      target: "固定凭据引用",
      configured: "已配置",
      missing: "未配置",
      writable: "可写",
      readonly: "只读",
      setup: "先到「设置 → 模型 → 添加模型提供商 → 第三方模型提供商」选择 openai，首次填入一把有效的对话 Key，配置模型并保存。",
      use: "然后在本页切换已绑定的 Key，回到会话选择 OpenAI 模型。切换从下一次模型请求生效。",
      manage: "打开 dsh-xlink 管理面板",
      refresh: "刷新",
      active: "生效中",
      noKey: "这个组织还没有绑定 Key。",
      empty: "还没有组织。请到 dsh-xlink 管理面板添加组织与 Key。",
      loading: "读取中…",
      retry: "重试",
      openFailed: "无法打开管理面板：",
      loadFailed: "读取 Key 状态失败：",
      activateFailed: "切换 Key 失败：",
      appOnly: "只能在 dsh-xlink 工作台中使用。",
      usageLoading: "用量读取中…",
      usagePrefix: "本月",
      usageLimit: "限额",
      usageRateLimited: "用量暂不可用（限流）",
      usageQuota: "额度或余额不足",
      usageFailed: "用量暂时不可用",
      usageRefreshing: "更新中…",
      usageRefreshLimited: "刷新受限，显示上次数据",
      usageRefreshFailed: "更新失败，显示上次数据",
      usageUpdated: "上次更新：",
    };

    const CSS = [
      ".xok-section{display:flex;flex-direction:column;gap:8px;height:100%;width:100%;max-width:100%;min-width:0;box-sizing:border-box;color:var(--dsw-alias-label-primary);font:inherit}",
      ".xok-head{display:grid;gap:2px;flex:none}",
      ".xok-title{margin:0;font-size:18px;line-height:24px;font-weight:600}",
      ".xok-muted{margin:0;color:var(--dsw-alias-label-secondary);font-size:12px;line-height:18px}",
      ".xok-error{margin:0;flex:none;color:var(--dsw-alias-state-error-primary);font-size:13px;line-height:20px;white-space:pre-wrap}",
      ".xok-card{border:.5px solid var(--dsw-alias-border-l2);background:var(--dsw-alias-bg-layer-1);border-radius:var(--dsw-radius-lg);padding:10px 12px;display:grid;gap:6px;flex:none;min-width:0;max-width:100%;box-sizing:border-box}",
      ".xok-cardHead{display:flex;align-items:center;gap:6px;flex-wrap:wrap;min-width:0}",
      ".xok-cardTitle{margin:0;font-size:14px;line-height:20px;font-weight:600}",
      ".xok-tag{display:inline-block;flex:none;max-width:100%;height:18px;box-sizing:border-box;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;border:.5px solid var(--dsw-alias-state-business-primary);border-radius:9px;padding:0 6px;font-size:11px;line-height:16px;color:var(--dsw-alias-state-business-primary)}",
      ".xok-tagMuted{border-color:var(--dsw-alias-border-l2);color:var(--dsw-alias-label-secondary)}",
      ".xok-ref{display:flex;align-items:center;gap:8px;flex-wrap:wrap;min-width:0;max-width:100%}",
      ".xok-code{font-family:var(--ds-font-family-code);font-size:12px;color:var(--dsw-alias-label-secondary);min-width:0;max-width:100%;overflow-wrap:anywhere;word-break:break-all;white-space:normal}",
      ".xok-actions{display:flex;gap:6px;flex-wrap:wrap}",
      ".xok-button{height:28px;border:.5px solid var(--dsw-alias-border-l3);border-radius:var(--dsw-radius-md);background:0 0;color:var(--dsw-alias-label-primary);padding:0 10px;font:inherit;font-size:13px;cursor:pointer}",
      ".xok-button:hover:not(:disabled){background:var(--dsw-alias-interactive-bg-hover)}",
      ".xok-button:disabled{opacity:.45;cursor:default}",
      ".xok-buttonPrimary{border-color:var(--dsw-alias-state-business-primary);background:var(--dsw-alias-state-business-primary);color:var(--dsw-alias-label-on-color)}",
      ".xok-org{display:grid;gap:4px;border-top:.5px solid var(--dsw-alias-border-l2);padding-top:8px;min-width:0}",
      ".xok-org:first-child{border-top:none;padding-top:0}",
      ".xok-orgCard{display:flex;flex-direction:column;flex:0 1 auto;min-height:180px}",
      ".xok-orgs{display:grid;gap:6px;flex:1 1 auto;min-height:0;overflow-y:auto;overscroll-behavior:contain}",
      ".xok-orgHead{display:flex;align-items:center;gap:2px 8px;flex-wrap:wrap;min-width:0}",
      ".xok-orgName{font-size:13px;line-height:20px;font-weight:600}",
      ".xok-usage{display:block;flex:1 1 280px;min-width:0;max-width:100%;font-size:11px;line-height:18px;color:var(--dsw-alias-label-secondary);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}",
      ".xok-keys{display:grid;gap:2px}",
      ".xok-key{display:flex;align-items:center;gap:6px;padding:4px 8px;border-radius:var(--dsw-radius-md);background:var(--dsw-alias-bg-module-platform);cursor:pointer;min-width:0;max-width:100%;box-sizing:border-box}",
      ".xok-keyText{display:flex;align-items:center;gap:6px;flex:1;min-width:0;flex-wrap:wrap}",
      ".xok-keyName{font-size:13px;line-height:19px}",
      ".xok-radio{flex:none;margin:0;accent-color:var(--dsw-alias-state-business-primary)}",
    ].join("\n");

    let sequence = 0;

    async function call(method, payload) {
      const rpcId = "xok-" + Date.now() + "-" + (++sequence);
      const response = await fetch(ROUTE, {
        method: "POST",
        credentials: "same-origin",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ type: "client-request", rpcId: rpcId, method: method, payload: payload || {} }),
      });
      if (!response.ok) throw new Error("HTTP " + response.status);
      const envelope = await response.json();
      if (envelope.type !== "server-response" || envelope.rpcId !== rpcId) {
        throw new Error("响应信封不匹配");
      }
      if (envelope.result?.ok !== true) {
        throw new Error(String(envelope.result?.error?.message || envelope.result?.error?.code || "请求失败"));
      }
      return envelope.result.value;
    }

    function shortMask(value) {
      if (typeof value !== "string" || value.length === 0) return "";
      const prefix = value.startsWith("sk-proj-") ? "sk-proj-" : value.startsWith("sk-") ? "sk-" : "";
      return prefix + "…" + value.slice(-4);
    }

    function formatMoney(value, currency) {
      const number = Number(value ?? 0);
      const code = String(currency ?? "usd").toLowerCase();
      return code === "usd" ? "$" + number.toFixed(2) : number.toFixed(2) + " " + code.toUpperCase();
    }

    function formatCount(value) {
      return new Intl.NumberFormat("zh-CN").format(Number(value ?? 0));
    }

    function Section() {
      const [state, setState] = useState(null);
      const [loading, setLoading] = useState(true);
      const [error, setError] = useState("");
      const [busy, setBusy] = useState(false);
      const [billing, setBilling] = useState({});

      const loadSeq = useRef(0);

      async function loadBilling(accountId, snapshot, seq) {
        let result;
        try {
          const value = await call("billing", { accountId });
          result = value.error ? { value: snapshot, error: value.error }
            : value.available ? { value } : { error: {} };
        } catch (failure) {
          result = { value: snapshot, error: { message: String(failure?.message || failure) } };
        }
        if (seq === loadSeq.current) {
          setBilling((previous) => ({ ...previous, [accountId]: result }));
        }
      }

      async function load() {
        const seq = ++loadSeq.current;
        setLoading(true);
        setError("");
        try {
          const next = await call("state", { billingSnapshots: true });
          if (seq !== loadSeq.current) return;
          const entries = (next.accounts || []).filter((account) => account.adminKeyConfigured === true).map(({ id }) => {
            const value = next.billingSnapshots?.[id];
            return [id, { value, loading: !value || value.stale }];
          });
          setBilling(Object.fromEntries(entries));
          setState(next);
          for (const [id, entry] of entries) {
            if (entry.loading) void loadBilling(id, entry.value, seq);
          }
        } catch (failure) {
          if (seq === loadSeq.current) {
            setError(L.loadFailed + String(failure?.message || failure));
            setBilling((previous) => Object.fromEntries(Object.entries(previous).map(([id, entry]) => [
              id, entry.loading ? { value: entry.value, error: {} } : entry,
            ])));
          }
        } finally {
          if (seq === loadSeq.current) setLoading(false);
        }
      }

      useEffect(() => {
        void load();
        return () => { loadSeq.current++; };
      }, []);

      async function activate(keyId) {
        setBusy(true);
        setError("");
        try {
          setState(await call("activateKey", { keyId: keyId }));
        } catch (failure) {
          setError(L.activateFailed + String(failure?.message || failure));
        } finally {
          setBusy(false);
        }
      }

      async function openManager() {
        try {
          const tauri = globalThis.__TAURI__?.core;
          if (!tauri || typeof tauri.invoke !== "function") throw new Error(L.appOnly);
          try {
            await tauri.invoke("open_openai_keys_manager");
          } catch {
            await tauri.invoke("focus_main_shell");
          }
        } catch (failure) {
          setError(L.openFailed + String(failure?.message || failure));
        }
      }

      if (loading && state === null) {
        return e("section", { className: "xok-section" },
          e("style", null, CSS),
          e("p", { className: "xok-muted" }, L.loading),
        );
      }

      if (state === null) {
        return e("section", { className: "xok-section" },
          e("style", null, CSS),
          e("p", { className: "xok-error", role: "alert" }, error),
          e("div", { className: "xok-actions" },
            e("button", { type: "button", className: "xok-button xok-buttonPrimary", onClick: load }, L.retry),
          ),
        );
      }

      const accounts = state.accounts || [];
      const keys = state.keys || [];
      const activeKey = keys.find((key) => key.active);
      const activeAccountId = activeKey?.accountId || null;

      function accountKeys(accountId) {
        return keys.filter((key) => key.accountId === accountId);
      }

      function usageText(entry = {}) {
        const { value, loading, error } = entry;
        const rateLimited = error?.code === "rate_limited" || error?.code === "local_rate_limited";
        if (!value && error) {
          if (rateLimited) return L.usageRateLimited;
          if (error.code === "insufficient_quota") return L.usageQuota;
          return L.usageFailed;
        }
        if (!value) return L.usageLoading;
        const limit = value.spendLimit ?? value.rows?.find((row) => row.spendLimit)?.spendLimit;
        const summary = L.usagePrefix + " " + formatMoney(value.totalCost, value.currency)
          + " · " + formatCount(Number(value.inputTokens || 0) + Number(value.outputTokens || 0)) + " tok"
          + " · " + formatCount(value.requests) + " 次";
        const status = loading ? L.usageRefreshing
          : rateLimited ? L.usageRefreshLimited : error ? L.usageRefreshFailed : "";
        return [summary, status, limit && L.usageLimit + " " + formatMoney(limit.amount, limit.currency)].filter(Boolean).join(" · ");
      }

      return e("section", { className: "xok-section" },
        e("style", null, CSS),
        e("div", { className: "xok-head" },
          e("h2", { className: "xok-title" }, L.title),
          e("p", { className: "xok-muted" }, L.intro),
        ),
        error === "" ? null : e("p", { className: "xok-error", role: "alert" }, error),

        e("div", { className: "xok-card" },
          e("div", { className: "xok-cardHead" },
            e("h3", { className: "xok-cardTitle" }, L.target),
            e("span", { className: "xok-tag" + (state.target?.configured ? "" : " xok-tagMuted") }, state.target?.configured ? L.configured : L.missing),
            e("span", { className: "xok-tag xok-tagMuted" }, state.target?.writable ? L.writable : L.readonly),
            activeKey ? e("span", { className: "xok-tag" }, L.active + ": " + activeKey.label) : null,
          ),
          e("div", { className: "xok-ref" },
            e("code", { className: "xok-code" }, state.targetRef),
            state.target?.masked ? e("code", { className: "xok-code" }, shortMask(state.target.masked)) : null,
          ),
          e("p", { className: "xok-muted" }, L.setup),
          e("p", { className: "xok-muted" }, L.use),
          e("div", { className: "xok-actions" },
            e("button", { type: "button", className: "xok-button", onClick: openManager }, L.manage),
            e("button", { type: "button", className: "xok-button", disabled: busy || loading, onClick: load }, L.refresh),
          ),
        ),

        e("div", { className: accounts.length === 0 ? "xok-card" : "xok-card xok-orgCard" },
          e("div", { className: "xok-cardHead" }, e("h3", { className: "xok-cardTitle" }, "组织")),
          accounts.length === 0 ? e("p", { className: "xok-muted" }, L.empty) : e("div", { className: "xok-orgs" }, accounts.map((account) => {
            const list = accountKeys(account.id);
            const usage = billing[account.id];
            const updated = usage?.value?.fetchedAt;
            const usageSummary = usageText(usage);
            return e("div", { className: "xok-org", key: account.id },
              e("div", { className: "xok-orgHead" },
                e("strong", { className: "xok-orgName" }, account.label),
                activeAccountId === account.id ? e("span", { className: "xok-tag" }, L.active) : null,
                account.adminKeyConfigured === true
                  ? e("div", {
                      className: "xok-usage",
                      title: [updated && L.usageUpdated + new Date(updated).toLocaleString("zh-CN"), usage?.error?.message, usageSummary].filter(Boolean).join("\n"),
                    }, usageSummary)
                  : null,
              ),
              list.length === 0
                ? e("p", { className: "xok-muted" }, L.noKey)
                : e("div", { className: "xok-keys" },
                    list.map((key) => e("label", { className: "xok-key", key: key.id },
                      e("input", {
                        className: "xok-radio",
                        type: "radio",
                        name: "xok-active-key",
                        checked: key.active === true,
                        disabled: busy || loading || state.target?.writable !== true,
                        onChange: () => activate(key.id),
                        "aria-label": key.label,
                      }),
                      e("span", { className: "xok-keyText" },
                        e("span", { className: "xok-keyName" }, key.label),
                        e("code", { className: "xok-code" }, "sk-..." + key.last4),
                      ),
                      key.active ? e("span", { className: "xok-tag" }, L.active) : null,
                    )),
                  ),
            );
          })),
        ),
      );
    }

    return {
      inject: ["slots"],
      apply(ctx) {
        ctx.slots.inject("settings.section", () => ctx.slots.register({
          name: "settings.section",
          id: "xlink-openai-keys",
          order: 30,
          label: () => L.nav,
        }, Section));
      },
    };
  },
});
