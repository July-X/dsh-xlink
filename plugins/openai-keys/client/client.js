/**
 * xlink-openai-keys 客户端半边：设置页。
 *
 * 完整 Key 永远不下发到这里；页面只拿 last4 与掩码。所有动作走
 * `/api/xlink-openai-keys` 的 exact fetch route，由 Host 读写凭据与
 * OpenAI Admin API。
 *
 * 整个文件必须自包含，且所有声明都在 factory 闭包里：client-hmr 会在
 * 束文件变化时重新求值，顶层 const 第二次会直接炸掉整条 entry。
 */
window.__ModuleLoader__.load({
  id: "xlink-openai-keys",
  factory(require) {
    const React = require("react");
    const h = React.createElement;
    const { useCallback, useEffect, useState } = React;
    const ROUTE = "/api/xlink-openai-keys";
    const BILLING_URL = "https://platform.openai.com/settings/organization/billing/overview";
    const USAGE_URL = "https://platform.openai.com/analytics/usage";

    const STRINGS = {
      zh: {
        locale: "zh-CN",
        nav: "OpenAI API Key 管理",
        title: "OpenAI API Key 管理",
        intro: "按组织管理 Key。active Key 会写入当前模型使用的凭据引用，下一次模型请求生效；不需要重启。",
        targetTitle: "当前模型引用",
        targetHint: "必须与 Models 页对应 provider 的 apiKeyEnv 一致（默认 OPENAI_API_KEY）。",
        targetSave: "保存引用",
        configured: "已配置",
        missing: "未配置",
        writable: "可写",
        readonly: "只读",
        source: "来源",
        originalBackup: "已备份原 Key",
        originalHint: "首次切换前，目标引用里的原值保存在本机凭据记录里。",
        restore: "恢复原 Key",
        accountsTitle: "组织",
        addAccount: "添加组织",
        accountPlaceholder: "例如：个人 / 团队 A",
        add: "添加",
        addKey: "添加 Key",
        keyLabelPlaceholder: "备注（可选）",
        keyPlaceholder: "sk-...",
        addKeyButton: "添加 Key",
        noAccounts: "先添加一个组织，再添加 Key。",
        active: "生效中",
        activate: "设为生效",
        remove: "删除",
        confirm: "确认删除",
        cancel: "取消",
        activeDelete: "生效中的 Key 不能删除，先切换到另一把。",
        adminTitle: "Admin key（可选）",
        adminHint: "填了才查询这个组织的 costs/usage；不填就留空。Admin key 是组织级高权限凭据。",
        adminSave: "保存 Admin key",
        adminClear: "清除",
        adminPlaceholder: "sk-admin-...",
        billingTitle: "本月费用与用量（UTC）",
        billingRefresh: "刷新",
        billingLoading: "读取中…",
        billingNoAdmin: "未配置 Admin key，账单留空。",
        billingLink: "打开 OpenAI Billing",
        usageLink: "打开 Usage",
        creditNote: "Credit grants 余额：OpenAI 官方 API 不提供读取，只能在 Billing 网页查看。",
        billingError: "读取失败",
        billingEmpty: "本月没有可显示的记录。",
        mappingError: "项目 Key 列表读取失败；费用和用量仍显示，但部分 Key 名称可能未匹配。",
        totalCost: "本月费用",
        totalTokens: "Token",
        totalRequests: "请求",
        tableKey: "Key",
        tableCost: "费用",
        tableTokens: "Token",
        tableRequests: "请求",
        tableLimit: "月度限额",
        tableLastUsed: "最近使用",
        unmatched: "未匹配",
        ambiguous: "后缀重复",
        unattributed: "未归属",
        none: "—",
        errorPrefix: "操作失败：",
        loading: "加载中…",
        retry: "重试",
        updatedAt: "更新于",
      },
      en: {
        locale: "en-US",
        nav: "OpenAI API keys",
        title: "OpenAI API keys",
        intro: "Manage keys by organization. The active key is written to the credential reference used by the selected model and applies on the next request; no restart is needed.",
        targetTitle: "Active model reference",
        targetHint: "Must match the provider's apiKeyEnv on the Models page (default OPENAI_API_KEY).",
        targetSave: "Save reference",
        configured: "Configured",
        missing: "Not configured",
        writable: "Writable",
        readonly: "Read-only",
        source: "Source",
        originalBackup: "Original key backed up",
        originalHint: "The value in the target reference before the first switch is kept in the local credential record.",
        restore: "Restore original",
        accountsTitle: "Organizations",
        addAccount: "Add organization",
        accountPlaceholder: "e.g. Personal / Team A",
        add: "Add",
        addKey: "Add key",
        keyLabelPlaceholder: "Label (optional)",
        keyPlaceholder: "sk-...",
        addKeyButton: "Add key",
        noAccounts: "Add an organization before adding keys.",
        active: "Active",
        activate: "Make active",
        remove: "Delete",
        confirm: "Confirm delete",
        cancel: "Cancel",
        activeDelete: "The active key cannot be deleted; switch to another key first.",
        adminTitle: "Admin key (optional)",
        adminHint: "Only a configured Admin key enables costs/usage for this organization; otherwise the billing area stays blank. An Admin key is an organization-wide high-privilege credential.",
        adminSave: "Save Admin key",
        adminClear: "Clear",
        adminPlaceholder: "sk-admin-...",
        billingTitle: "This month's cost and usage (UTC)",
        billingRefresh: "Refresh",
        billingLoading: "Loading…",
        billingNoAdmin: "No Admin key, billing left blank.",
        billingLink: "Open OpenAI Billing",
        usageLink: "Open Usage",
        creditNote: "Credit grants balance: the official OpenAI API does not expose it; view it on the Billing page.",
        billingError: "Failed to load",
        billingEmpty: "No records for this month.",
        mappingError: "Could not list project keys; cost and usage still show, but some key names may be unmatched.",
        totalCost: "Month cost",
        totalTokens: "Tokens",
        totalRequests: "Requests",
        tableKey: "Key",
        tableCost: "Cost",
        tableTokens: "Tokens",
        tableRequests: "Requests",
        tableLimit: "Monthly limit",
        tableLastUsed: "Last used",
        unmatched: "Unmatched",
        ambiguous: "Duplicate suffix",
        unattributed: "Unattributed",
        none: "—",
        errorPrefix: "Failed: ",
        loading: "Loading…",
        retry: "Retry",
        updatedAt: "Updated",
      },
    };
    const L = STRINGS[String(globalThis.navigator?.language ?? "").toLowerCase().startsWith("zh") ? "zh" : "en"];

    const CSS = [
      ".xok-section{display:grid;gap:16px;max-width:960px;color:var(--dsw-alias-label-primary);font:inherit}",
      ".xok-head{display:grid;gap:4px}",
      ".xok-title{margin:0;font-size:18px;line-height:26px;font-weight:600}",
      ".xok-intro{margin:0;color:var(--dsw-alias-label-secondary);font-size:13px;line-height:20px}",
      ".xok-card{border:.5px solid var(--dsw-alias-border-l2);background:var(--dsw-alias-bg-layer-1);border-radius:var(--dsw-radius-lg);padding:14px;display:grid;gap:12px}",
      ".xok-cardHead{display:flex;align-items:center;gap:8px;flex-wrap:wrap}",
      ".xok-cardTitle{margin:0;font-size:14px;line-height:22px;font-weight:600}",
      ".xok-muted{color:var(--dsw-alias-label-secondary);font-size:12px;line-height:18px}",
      ".xok-error{color:var(--dsw-alias-state-error-primary);font-size:13px;line-height:20px;margin:0;white-space:pre-wrap}",
      ".xok-row{display:flex;align-items:center;gap:8px;flex-wrap:wrap}",
      ".xok-grow{flex:1 1 220px;min-width:0}",
      ".xok-input{box-sizing:border-box;width:100%;height:32px;border:.5px solid var(--dsw-alias-border-l4);border-radius:var(--dsw-radius-md);background:var(--dsw-alias-bg-layer-1);color:var(--dsw-alias-label-primary);padding:0 10px;font:inherit;font-size:13px}",
      ".xok-input:focus{border-color:var(--dsw-alias-state-business-primary);outline:none}",
      ".xok-input::placeholder{color:var(--dsw-alias-label-tertiary)}",
      ".xok-button{box-sizing:border-box;height:32px;border:.5px solid var(--dsw-alias-border-l3);border-radius:var(--dsw-radius-md);background:0 0;color:var(--dsw-alias-label-primary);padding:0 12px;font:inherit;font-size:13px;cursor:pointer}",
      ".xok-button:hover:not(:disabled){background:var(--dsw-alias-interactive-bg-hover)}",
      ".xok-button:disabled{opacity:.45;cursor:default}",
      ".xok-buttonPrimary{border-color:var(--dsw-alias-state-business-primary);background:var(--dsw-alias-state-business-primary);color:var(--dsw-alias-label-on-color)}",
      ".xok-buttonDanger{color:var(--dsw-alias-state-error-primary)}",
      ".xok-tag{display:inline-flex;align-items:center;height:20px;border:.5px solid var(--dsw-alias-state-business-primary);border-radius:10px;padding:0 8px;font-size:11px;line-height:20px;color:var(--dsw-alias-state-business-primary)}",
      ".xok-tagMuted{background:var(--dsw-alias-bg-module-platform);color:var(--dsw-alias-label-secondary)}",
      ".xok-account{border-top:.5px solid var(--dsw-alias-border-l2);padding-top:12px;display:grid;gap:10px}",
      ".xok-account:first-child{border-top:none;padding-top:0}",
      ".xok-keyList{display:grid;gap:6px}",
      ".xok-key{display:grid;grid-template-columns:24px minmax(0,1fr) auto;gap:8px;align-items:center;padding:6px 8px;border-radius:var(--dsw-radius-md);background:var(--dsw-alias-bg-module-platform)}",
      ".xok-keyMain{display:grid;gap:2px;min-width:0}",
      ".xok-keyName{font-size:13px;line-height:19px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}",
      ".xok-keyMask{font-family:var(--ds-font-family-code);font-size:12px;line-height:18px;color:var(--dsw-alias-label-secondary)}",
      ".xok-radio{accent-color:var(--dsw-alias-state-business-primary)}",
      ".xok-actions{display:flex;align-items:center;gap:6px;flex-wrap:wrap}",
      ".xok-billingGrid{display:grid;grid-template-columns:repeat(auto-fit,minmax(120px,1fr));gap:8px}",
      ".xok-metric{border:.5px solid var(--dsw-alias-border-l2);border-radius:var(--dsw-radius-md);padding:8px 10px;display:grid;gap:2px}",
      ".xok-metricLabel{font-size:11px;line-height:16px;color:var(--dsw-alias-label-secondary)}",
      ".xok-metricValue{font-size:16px;line-height:24px;font-weight:600}",
      ".xok-table{width:100%;border-collapse:collapse;font-size:12px;line-height:18px}",
      ".xok-table th{text-align:left;font-weight:500;color:var(--dsw-alias-label-secondary);padding:4px 6px;border-bottom:.5px solid var(--dsw-alias-border-l2);white-space:nowrap}",
      ".xok-table td{padding:4px 6px;border-bottom:.5px solid var(--dsw-alias-border-l1);vertical-align:top}",
      ".xok-table tr:last-child td{border-bottom:none}",
      ".xok-link{color:var(--dsw-alias-state-business-primary);text-decoration:none;font-size:12px}",
      ".xok-link:hover{text-decoration:underline}",
      ".xok-notice{border:.5px solid var(--dsw-alias-border-l2);border-radius:var(--dsw-radius-md);padding:8px 10px;display:flex;gap:8px;align-items:flex-start;flex-wrap:wrap}",
      ".xok-divider{height:.5px;background:var(--dsw-alias-border-l1)}",
      ".xok-select{max-width:260px}",
    ].join("\n");

    let rpcCounter = 0;

    async function call(method, payload) {
      const rpcId = "xok-" + Date.now() + "-" + (++rpcCounter);
      const response = await fetch(ROUTE, {
        method: "POST",
        credentials: "same-origin",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ type: "client-request", rpcId: rpcId, method: method, payload: payload ?? {} }),
      });
      if (!response.ok) throw new Error("HTTP " + response.status);
      const envelope = await response.json();
      if (envelope?.type !== "server-response" || envelope?.rpcId !== rpcId) {
        throw new Error("响应信封不匹配");
      }
      if (envelope.result?.ok !== true) {
        const error = new Error(String(envelope.result?.error?.message ?? envelope.result?.error?.code ?? "request failed"));
        error.code = String(envelope.result?.error?.code ?? "host_error");
        throw error;
      }
      return envelope.result.value;
    }

    function money(value, currency) {
      const number = Number(value ?? 0);
      const code = String(currency ?? "usd").toLowerCase();
      return code === "usd" ? "$" + number.toFixed(2) : number.toFixed(2) + " " + code.toUpperCase();
    }

    function count(value) {
      return new Intl.NumberFormat(L.locale).format(Number(value ?? 0));
    }

    function timeText(value) {
      if (typeof value !== "string" || value.length === 0) return L.none;
      const date = new Date(value);
      return Number.isNaN(date.getTime()) ? L.none : date.toLocaleString(L.locale);
    }

    function unixTimeText(value) {
      if (!Number.isFinite(Number(value)) || Number(value) <= 0) return L.none;
      return new Date(Number(value) * 1000).toLocaleString(L.locale);
    }

    function keyMask(last4) {
      return "••••••" + String(last4 ?? "");
    }

    function Section() {
      const [state, setState] = useState(null);
      const [error, setError] = useState("");
      const [busy, setBusy] = useState("");
      const [targetDraft, setTargetDraft] = useState("");
      const [accountDraft, setAccountDraft] = useState("");
      const [keyDraft, setKeyDraft] = useState({ accountId: "", label: "", key: "" });
      const [adminDraft, setAdminDraft] = useState({});
      const [billing, setBilling] = useState({});
      const [confirmRemove, setConfirmRemove] = useState("");

      const loadBilling = useCallback(async (accountId, refresh) => {
        setBilling((previous) => ({ ...previous, [accountId]: { loading: true } }));
        try {
          const result = await call("billing", { accountId: accountId, refresh: refresh === true });
          setBilling((previous) => ({ ...previous, [accountId]: { ...result, loading: false } }));
        } catch (failure) {
          setBilling((previous) => ({
            ...previous,
            [accountId]: { loading: false, available: true, error: { message: String(failure?.message ?? failure) } },
          }));
        }
      }, []);

      const refresh = useCallback(async (next) => {
        try {
          const view = next ?? await call("state");
          setState(view);
          setTargetDraft(view.targetRef);
          await Promise.all(view.accounts
            .filter((account) => account.adminKeyConfigured)
            .map((account) => loadBilling(account.id, false)));
        } catch (failure) {
          setError(String(failure?.message ?? failure));
        }
      }, [loadBilling]);

      useEffect(() => {
        void refresh();
      }, [refresh]);

      useEffect(() => {
        const ids = state?.accounts?.map((account) => account.id) ?? [];
        if (ids.length === 0) {
          if (keyDraft.accountId !== "") setKeyDraft((previous) => ({ ...previous, accountId: "" }));
          return;
        }
        if (!ids.includes(keyDraft.accountId)) {
          setKeyDraft((previous) => ({ ...previous, accountId: ids[0] }));
        }
      }, [keyDraft.accountId, state]);

      async function run(label, action) {
        setBusy(label);
        setError("");
        try {
          await action();
        } catch (failure) {
          setError(L.errorPrefix + String(failure?.message ?? failure));
        } finally {
          setBusy("");
        }
      }

      if (state === null) {
        return h("section", { className: "xok-section" },
          h("style", null, CSS),
          h("div", { className: "xok-head" }, h("h2", { className: "xok-title" }, L.title), h("p", { className: "xok-intro" }, L.intro)),
          error === "" ? h("p", { className: "xok-muted" }, L.loading) : h("p", { className: "xok-error", role: "alert" }, error),
        );
      }

      const accounts = state.accounts;
      const activeKey = state.keys.find((key) => key.active) ?? null;
      const busyAny = busy !== "";

      function accountKeys(accountId) {
        return state.keys.filter((key) => key.accountId === accountId);
      }

      function renderBilling(account) {
        if (!account.adminKeyConfigured) {
          return h("div", { className: "xok-notice" },
            h("span", { className: "xok-muted" }, L.billingNoAdmin),
            h("a", { className: "xok-link", href: BILLING_URL, target: "_blank", rel: "noreferrer" }, L.billingLink),
          );
        }
        const info = billing[account.id];
        if (info === undefined || info.loading === true) {
          return h("p", { className: "xok-muted" }, L.billingLoading);
        }
        if (info.error !== undefined) {
          return h("div", { className: "xok-notice" },
            h("p", { className: "xok-error", role: "alert" }, L.billingError + ": " + String(info.error.message ?? "")),
            h("button", { type: "button", className: "xok-button", disabled: busyAny, onClick: () => run("billing:" + account.id, () => loadBilling(account.id, true)) }, L.retry),
          );
        }
        const rows = Array.isArray(info.rows) ? info.rows : [];
        const table = rows.length === 0
          ? h("p", { className: "xok-muted" }, L.billingEmpty)
          : h("table", { className: "xok-table" },
              h("thead", null, h("tr", null,
                h("th", null, L.tableKey),
                h("th", null, L.tableCost),
                h("th", null, L.tableTokens),
                h("th", null, L.tableLimit),
                h("th", null, L.tableLastUsed),
              )),
              h("tbody", null, rows.map((row, index) => {
                const base = row.label
                  ?? row.redactedValue
                  ?? row.apiKeyId
                  ?? L.unattributed;
                const name = row.match === "ambiguous"
                  ? base + " (" + L.ambiguous + ")"
                  : row.match === "unmatched"
                    ? base + " (" + L.unmatched + ")"
                    : base;
                const tokens = count(row.inputTokens) + " in / " + count(row.outputTokens) + " out";
                return h("tr", { key: String(row.storedKeyId ?? row.apiKeyId ?? "row-" + index) },
                  h("td", { title: row.apiKeyId ?? "" }, name),
                  h("td", null, money(row.cost, info.currency)),
                  h("td", null, tokens),
                  h("td", null, row.spendLimit === null ? L.none : money(row.spendLimit.amount, row.spendLimit.currency)),
                  h("td", null, unixTimeText(row.lastUsedAt)),
                );
              })),
            );
        return h("div", { className: "xok-card" },
          h("div", { className: "xok-cardHead" },
            h("h3", { className: "xok-cardTitle" }, L.billingTitle),
            h("span", { className: "xok-tag xok-tagMuted" }, info.month ?? ""),
            h("span", { className: "xok-grow" }),
            h("button", { type: "button", className: "xok-button", disabled: busyAny, onClick: () => run("billing:" + account.id, () => loadBilling(account.id, true)) }, L.billingRefresh),
          ),
          h("div", { className: "xok-billingGrid" },
            h("div", { className: "xok-metric" }, h("span", { className: "xok-metricLabel" }, L.totalCost), h("span", { className: "xok-metricValue" }, money(info.totalCost, info.currency))),
            h("div", { className: "xok-metric" }, h("span", { className: "xok-metricLabel" }, L.totalTokens), h("span", { className: "xok-metricValue" }, count(Number(info.inputTokens ?? 0) + Number(info.outputTokens ?? 0)))),
            h("div", { className: "xok-metric" }, h("span", { className: "xok-metricLabel" }, L.totalRequests), h("span", { className: "xok-metricValue" }, count(info.requests))),
          ),
          typeof info.mappingError === "string" ? h("p", { className: "xok-muted" }, L.mappingError) : null,
          table,
          h("p", { className: "xok-muted" }, L.updatedAt + " " + timeText(info.fetchedAt)),
        );
      }

      return h("section", { className: "xok-section" },
        h("style", null, CSS),
        h("div", { className: "xok-head" },
          h("h2", { className: "xok-title" }, L.title),
          h("p", { className: "xok-intro" }, L.intro),
        ),
        error === "" ? null : h("p", { className: "xok-error", role: "alert" }, error),

        h("div", { className: "xok-card" },
          h("div", { className: "xok-cardHead" },
            h("h3", { className: "xok-cardTitle" }, L.targetTitle),
            h("span", { className: "xok-tag" + (state.target.configured ? "" : " xok-tagMuted") }, state.target.configured ? L.configured : L.missing),
            h("span", { className: "xok-tag xok-tagMuted" }, state.target.writable ? L.writable : L.readonly),
            activeKey === null ? null : h("span", { className: "xok-tag" }, L.active + ": " + activeKey.label),
          ),
          h("p", { className: "xok-muted" }, L.targetHint),
          h("div", { className: "xok-row" },
            h("input", {
              className: "xok-input xok-grow",
              value: targetDraft,
              onChange: (event) => setTargetDraft(event.target.value),
              spellCheck: false,
              "aria-label": L.targetTitle,
            }),
            h("button", {
              type: "button",
              className: "xok-button xok-buttonPrimary",
              disabled: busyAny || targetDraft === state.targetRef,
              onClick: () => run("target", async () => {
                const next = await call("setTargetRef", { ref: targetDraft });
                await refresh(next);
              }),
            }, L.targetSave),
          ),
          state.target.masked === null ? null : h("p", { className: "xok-muted" }, state.target.masked),
          state.original === null ? null : h("div", { className: "xok-notice" },
            h("span", { className: "xok-muted" }, L.originalBackup + ": " + L.originalHint),
            h("span", { className: "xok-grow" }),
            h("button", {
              type: "button",
              className: "xok-button",
              disabled: busyAny,
              onClick: () => run("restore", async () => {
                const next = await call("restoreOriginal");
                await refresh(next);
              }),
            }, L.restore),
          ),
        ),

        h("div", { className: "xok-card" },
          h("div", { className: "xok-cardHead" }, h("h3", { className: "xok-cardTitle" }, L.accountsTitle)),
          accounts.length === 0 ? h("p", { className: "xok-muted" }, L.noAccounts) : null,
          accounts.map((account) => h("div", { className: "xok-account", key: account.id },
            h("div", { className: "xok-cardHead" },
              h("strong", null, account.label),
              h("span", { className: "xok-tag xok-tagMuted" }, account.adminKeyConfigured ? L.adminTitle + ": " + L.configured : L.adminTitle + ": " + L.missing),
              h("span", { className: "xok-grow" }),
              accountKeys(account.id).length === 0
                ? h("button", {
                    type: "button",
                    className: "xok-button xok-buttonDanger",
                    disabled: busyAny,
                    onClick: () => run("account:" + account.id, async () => {
                      const next = await call("removeAccount", { accountId: account.id });
                      await refresh(next);
                    }),
                  }, L.remove)
                : null,
            ),

            h("div", { className: "xok-notice" },
              h("div", { className: "xok-grow" },
                h("div", { className: "xok-muted" }, L.adminHint),
                account.adminKeyMasked === null ? null : h("div", { className: "xok-keyMask" }, account.adminKeyMasked),
              ),
              h("input", {
                className: "xok-input xok-grow",
                type: "password",
                autoComplete: "new-password",
                placeholder: L.adminPlaceholder,
                value: adminDraft[account.id] ?? "",
                onChange: (event) => setAdminDraft((previous) => ({ ...previous, [account.id]: event.target.value })),
                "aria-label": L.adminTitle + ": " + account.label,
              }),
              h("button", {
                type: "button",
                className: "xok-button xok-buttonPrimary",
                disabled: busyAny || (adminDraft[account.id] ?? "").trim().length === 0,
                onClick: () => run("admin:" + account.id, async () => {
                  const next = await call("setAdminKey", { accountId: account.id, key: adminDraft[account.id] ?? "" });
                  setAdminDraft((previous) => ({ ...previous, [account.id]: "" }));
                  await refresh(next);
                }),
              }, L.adminSave),
              account.adminKeyConfigured ? h("button", {
                type: "button",
                className: "xok-button",
                disabled: busyAny,
                onClick: () => run("admin-clear:" + account.id, async () => {
                  const next = await call("clearAdminKey", { accountId: account.id });
                  setBilling((previous) => { const copy = { ...previous }; delete copy[account.id]; return copy; });
                  await refresh(next);
                }),
              }, L.adminClear) : null,
            ),

            renderBilling(account),

            h("div", { className: "xok-keyList" },
              accountKeys(account.id).map((key) => h("div", { className: "xok-key", key: key.id },
                h("input", {
                  className: "xok-radio",
                  type: "radio",
                  name: "xok-active-key",
                  checked: key.active,
                  disabled: busyAny || !state.target.writable,
                  onChange: () => run("activate:" + key.id, async () => {
                    const next = await call("activateKey", { keyId: key.id });
                    await refresh(next);
                  }),
                  "aria-label": L.activate + ": " + key.label,
                }),
                h("div", { className: "xok-keyMain" },
                  h("span", { className: "xok-keyName" }, key.label, key.active ? h("span", { className: "xok-tag", style: { marginLeft: "8px" } }, L.active) : null),
                  h("span", { className: "xok-keyMask" }, keyMask(key.last4)),
                ),
                h("div", { className: "xok-actions" },
                  confirmRemove === key.id ? h(React.Fragment, null,
                    h("button", { type: "button", className: "xok-button xok-buttonDanger", disabled: busyAny, onClick: () => run("remove:" + key.id, async () => {
                      const next = await call("removeKey", { keyId: key.id });
                      setConfirmRemove("");
                      await refresh(next);
                    }) }, L.confirm),
                    h("button", { type: "button", className: "xok-button", disabled: busyAny, onClick: () => setConfirmRemove("") }, L.cancel),
                  ) : h("button", {
                    type: "button",
                    className: "xok-button xok-buttonDanger",
                    disabled: busyAny || key.active,
                    title: key.active ? L.activeDelete : "",
                    onClick: () => setConfirmRemove(key.id),
                  }, L.remove),
                ),
              )),
            ),

          )),

          accounts.length === 0 ? null : h("div", { className: "xok-row" },
            h("select", {
              className: "xok-input xok-select",
              value: keyDraft.accountId,
              onChange: (event) => setKeyDraft((previous) => ({ ...previous, accountId: event.target.value })),
              "aria-label": L.accountsTitle,
            }, accounts.map((account) => h("option", { value: account.id, key: account.id }, account.label))),
            h("input", {
              className: "xok-input xok-grow",
              placeholder: L.keyLabelPlaceholder,
              value: keyDraft.label,
              onChange: (event) => setKeyDraft((previous) => ({ ...previous, label: event.target.value })),
              "aria-label": L.keyLabelPlaceholder,
            }),
            h("input", {
              className: "xok-input xok-grow",
              type: "password",
              autoComplete: "new-password",
              placeholder: L.keyPlaceholder,
              value: keyDraft.key,
              onChange: (event) => setKeyDraft((previous) => ({ ...previous, key: event.target.value })),
              "aria-label": L.addKey,
            }),
            h("button", {
              type: "button",
              className: "xok-button xok-buttonPrimary",
              disabled: busyAny || keyDraft.accountId === "" || keyDraft.key.trim().length === 0,
              onClick: () => run("add-key", async () => {
                const added = await call("addKey", { accountId: keyDraft.accountId, label: keyDraft.label, key: keyDraft.key });
                setKeyDraft((previous) => ({ ...previous, label: "", key: "" }));
                let view = added.state;
                if (view.activeKeyId === null) {
                  try {
                    view = await call("activateKey", { keyId: added.keyId });
                  } catch (failure) {
                    await refresh(added.state);
                    throw failure;
                  }
                }
                await refresh(view);
              }),
            }, L.addKeyButton),
          ),

          h("div", { className: "xok-divider" }),
          h("div", { className: "xok-row" },
            h("input", {
              className: "xok-input xok-grow",
              placeholder: L.accountPlaceholder,
              value: accountDraft,
              onChange: (event) => setAccountDraft(event.target.value),
              "aria-label": L.addAccount,
            }),
            h("button", {
              type: "button",
              className: "xok-button xok-buttonPrimary",
              disabled: busyAny || accountDraft.trim().length === 0,
              onClick: () => run("add-account", async () => {
                const added = await call("addAccount", { label: accountDraft });
                setAccountDraft("");
                setKeyDraft((previous) => ({ ...previous, accountId: added.accountId }));
                await refresh(added.state);
              }),
            }, L.addAccount),
          ),
        ),

        h("div", { className: "xok-notice" },
          h("span", { className: "xok-muted" }, L.creditNote),
          h("span", { className: "xok-grow" }),
          h("a", { className: "xok-link", href: BILLING_URL, target: "_blank", rel: "noreferrer" }, L.billingLink),
          h("a", { className: "xok-link", href: USAGE_URL, target: "_blank", rel: "noreferrer" }, L.usageLink),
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
