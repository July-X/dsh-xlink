/**
 * DSH 工作台「设置 → OpenAI API Key」：组织、对话 Key、Admin key 与用量都在这里管理。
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
    const BILLING_URL = "https://platform.openai.com/settings/organization/billing/overview";

    const L = {
      nav: "OpenAI API Key",
      title: "OpenAI API Key",
      intro: "按组织管理多条 API Key，随时切换当前生效的 Key。切换从下一次模型请求生效。",
      target: "固定凭据引用",
      configured: "已配置",
      missing: "未配置",
      writable: "可写",
      readonly: "只读",
      setup: "先在「设置 → 模型 → 第三方模型提供商」选择 openai，填入一把有效的对话 Key 并保存模型。",
      active: "当前生效",
      none: "未指定生效 Key",
      external: "外部已有凭据",
      refresh: "刷新",
      refreshing: "刷新中…",
      restore: "恢复原 Key",
      org: "组织",
      addOrg: "添加组织",
      collapse: "收起",
      orgPlaceholder: "新组织名称，例如：个人 / 团队 A",
      rename: "重命名",
      removeOrg: "删除组织",
      saveName: "保存名称",
      cancel: "取消",
      convKeys: "对话 API Key",
      bindKey: "绑定 Key",
      addingKey: "绑定中…",
      noKey: "这个组织还没有对话 Key。",
      firstAuto: "绑第一把会自动设为当前生效。",
      firstReadonly: "绑第一把只存入列表；当前凭据引用只读，暂时不能设为生效。",
      keyPlaceholder: "备注，例如：日常主力",
      keySecret: "sk-…",
      activeTag: "生效中",
      setActive: "设为当前生效",
      delete: "删除",
      adminTitle: "Admin key · 查用量",
      adminHint: "只读该组织本月的费用、Token 与请求数；不会用于对话。",
      bindAdmin: "绑定 Admin key",
      updateAdmin: "更新 Admin key",
      replace: "更换",
      clear: "清除",
      clearAdmin: "清除 Admin key",
      bound: "已绑定",
      adminPlaceholder: "sk-admin-…",
      refreshUsage: "刷新用量",
      usageLoading: "读取用量中…",
      usageEmpty: "还没有读取这个组织的用量；点上方「刷新用量」读取。",
      cost: "本月费用",
      tokens: "Token",
      requests: "请求",
      input: "输入",
      output: "输出",
      detail: "Key 明细（",
      detailEnd: "）",
      colKey: "Key",
      colCost: "费用",
      colTokens: "Token",
      colLimit: "月度限额",
      colUsed: "最近使用",
      updated: "更新于 ",
      utc: " · 仅统计本月（UTC）",
      recentLabel: "最近使用时间",
      noRows: "本月没有可显示的用量记录。",
      noRowsRange: "该时间范围内没有使用记录。",
      billingNote: "API 只提供组织级费用和 Token；余额、付款方式与发票请查看 ",
      billingLink: "OpenAI Billing",
      mapping: "项目 Key 元数据读取受限（",
      mappingEnd: "），明细暂按 Key ID 展示。",
      emptyTitle: "按组织管理多把 Key",
      steps: [
        "先添加一个组织分组，例如「个人」或「团队」。",
        "绑定用于对话的 API Key；这个组织的第一把会自动设为当前生效。",
        "需要查看费用时再绑定 Admin key；费用、Token 和请求数只在工作台内展示。",
      ],
      loading: "正在读取 Key 状态…",
      loadFailed: "读取 Key 状态失败：",
      retry: "重试",
      activateFailed: "切换 Key 失败：",
      addedOrg: "已添加组织，接下来绑定对话 API Key",
      renamed: "已修改组织名称",
      removedOrg: "已删除组织",
      boundKey: "已绑定对话 API Key",
      boundFirst: "已绑定并设为当前生效的对话 API Key",
      activated: "已切换生效 Key：",
      restored: "已恢复接入前的原 Key",
      removedKey: "已删除 Key",
      boundAdmin: "已绑定 Admin key",
      clearedAdmin: "已清除 Admin key，账单不再查询",
      busy: "处理中…",
      close: "关闭",
      confirmRestore: "恢复接入前的原 Key（",
      confirmRestoreEnd: "）？",
      confirmRemoveOrg: "删除组织「",
      confirmRemoveOrgEnd: "」？",
      confirmRemoveKey: "删除这把对话 Key「",
      confirmRemoveKeyEnd: "」？",
      confirmClearAdmin: "清除该组织的 Admin key？清除后不再查询这个组织的用量。",
      activeDeleteTip: "当前生效中，请先切换到其他 Key 再删除",
      orgDeleteTip: "请先删除该组织下的所有对话 Key 后再删除组织",
      readonlyTip: "当前凭据引用只读，无法写入；请先在模型设置中检查",
      originalTip: "原 Key：",
      locate: "定位",
      targetTip: "凭据引用固定为 OPENAI_API_KEY，不可修改；「可写」只表示这里可以换 Key。",
    };

    const RECENT_OPTIONS = [
      ["all", "全部时间"],
      ["today", "今天"],
      ["yesterday", "昨天"],
      ["week", "本周至今"],
      ["month", "本月至今"],
      ["7", "最近 7 天"],
      ["14", "最近 14 天"],
      ["30", "最近 30 天"],
      ["90", "最近 90 天"],
    ];

    const CSS = [
      ".xok-section{display:flex;flex-direction:column;gap:10px;height:100%;width:100%;max-width:100%;min-width:0;box-sizing:border-box;color:var(--dsw-alias-label-primary);font:inherit}",
      ".xok-head{display:grid;gap:2px;flex:none}",
      ".xok-title{margin:0;font-size:18px;line-height:24px;font-weight:600}",
      ".xok-muted{margin:0;color:var(--dsw-alias-label-secondary);font-size:12px;line-height:18px}",
      ".xok-notice{display:flex;align-items:flex-start;justify-content:space-between;gap:8px;padding:8px 10px;border:.5px solid var(--dsw-alias-state-error-primary);border-radius:var(--dsw-radius-md);background:var(--dsw-alias-bg-layer-1);color:var(--dsw-alias-state-error-primary);font-size:12px;line-height:18px;overflow-wrap:anywhere;flex:none;min-width:0}",
      ".xok-noticeOk{border-color:var(--dsw-alias-state-success-primary);color:var(--dsw-alias-state-success-primary)}",
      ".xok-noticeWarn{border-color:var(--dsw-alias-state-warn-primary);color:var(--dsw-alias-state-warn-primary)}",
      ".xok-noticeBody{display:grid;gap:2px;min-width:0;overflow-wrap:anywhere}",
      ".xok-noticeTitle{font-weight:600}",
      ".xok-card{border:.5px solid var(--dsw-alias-border-l2);background:var(--dsw-alias-bg-layer-1);border-radius:var(--dsw-radius-lg);padding:12px 14px;display:grid;gap:8px;flex:none;min-width:0;max-width:100%;box-sizing:border-box}",
      ".xok-card,.xok-viewport,.xok-block,.xok-billing,.xok-keys,.xok-formBox{grid-template-columns:minmax(0,1fr)}",
      ".xok-row{display:flex;align-items:center;gap:6px 8px;flex-wrap:wrap;min-width:0}",
      ".xok-spread{justify-content:space-between}",
      ".xok-current{gap:6px 8px;overflow-wrap:anywhere;min-width:0}",
      ".xok-dot{flex:none;display:inline-block;width:7px;height:7px;border-radius:50%;background:var(--dsw-alias-border-l3)}",
      ".xok-dotOn{background:var(--dsw-alias-state-success-primary)}",
      ".xok-name{font-size:13px;line-height:20px;font-weight:600;overflow-wrap:anywhere}",
      ".xok-code{font-family:var(--ds-font-family-code);font-size:12px;color:var(--dsw-alias-label-secondary);min-width:0;max-width:100%;overflow-wrap:anywhere;word-break:break-all;white-space:normal}",
      ".xok-codeStrong{color:var(--dsw-alias-label-primary)}",
      ".xok-pill{display:inline-flex;align-items:center;gap:5px;min-width:0;max-width:100%;padding:2px 7px;border-radius:var(--dsw-radius-md);background:var(--dsw-alias-bg-module-platform);box-sizing:border-box}",
      ".xok-tag{display:inline-flex;align-items:center;flex:none;max-width:100%;height:20px;box-sizing:border-box;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;border:.5px solid var(--dsw-alias-state-business-primary);border-radius:10px;padding:0 7px;font-size:11px;line-height:18px;color:var(--dsw-alias-state-business-primary)}",
      ".xok-tagMuted{border-color:var(--dsw-alias-border-l2);color:var(--dsw-alias-label-secondary)}",
      ".xok-tagSuccess{border-color:var(--dsw-alias-state-success-primary);color:var(--dsw-alias-state-success-primary)}",
      ".xok-button{display:inline-flex;align-items:center;justify-content:center;gap:4px;min-height:28px;border:.5px solid var(--dsw-alias-border-l3);border-radius:var(--dsw-radius-md);background:0 0;color:var(--dsw-alias-label-primary);padding:0 10px;font:inherit;font-size:12px;line-height:18px;cursor:pointer;white-space:nowrap;box-sizing:border-box}",
      ".xok-button:hover:not(:disabled){background:var(--dsw-alias-interactive-bg-hover)}",
      ".xok-button:focus-visible,.xok-tab:focus-visible,.xok-radio:focus-visible,.xok-select:focus-visible,.xok-external:focus-visible{outline:2px solid var(--dsw-alias-state-business-primary);outline-offset:2px}",
      ".xok-button:disabled{opacity:.45;cursor:default}",
      ".xok-buttonPrimary{border-color:var(--dsw-alias-state-business-primary);background:var(--dsw-alias-state-business-primary);color:var(--dsw-alias-label-on-color)}",
      ".xok-buttonPrimary:hover:not(:disabled){background:var(--dsw-alias-state-business-primary);opacity:.9}",
      ".xok-buttonDangerSolid{border-color:var(--dsw-alias-state-error-primary);background:var(--dsw-alias-state-error-primary);color:var(--dsw-alias-label-on-color)}",
      ".xok-buttonText{border-color:transparent;background:transparent;padding:0 6px;color:var(--dsw-alias-label-secondary)}",
      ".xok-buttonDanger{border-color:transparent;background:transparent;padding:0 6px;color:var(--dsw-alias-state-error-primary)}",
      ".xok-buttonSmall{min-height:24px;padding:0 8px;font-size:11px}",
      ".xok-buttonText.xok-buttonSmall,.xok-buttonDanger.xok-buttonSmall{padding:0 6px}",
      ".xok-input{width:100%;min-width:0;height:30px;box-sizing:border-box;border:.5px solid var(--dsw-alias-border-l3);border-radius:var(--dsw-radius-md);background:var(--dsw-alias-bg-base);color:var(--dsw-alias-label-primary);padding:0 9px;font:inherit;font-size:12px}",
      ".xok-input::placeholder{color:var(--dsw-alias-label-secondary);opacity:.75}",
      ".xok-input:focus{outline:none;border-color:var(--dsw-alias-state-business-primary)}",
      ".xok-input:disabled{opacity:.55}",
      ".xok-orgBar{display:flex;align-items:flex-end;gap:8px;min-width:0;flex:none}",
      ".xok-tabs{display:flex;gap:2px;flex:1 1 auto;min-width:0;overflow-x:auto;overflow-y:hidden;overscroll-behavior:contain;border-bottom:.5px solid var(--dsw-alias-border-l2);scrollbar-width:none}",
      ".xok-tabs::-webkit-scrollbar{display:none}",
      ".xok-tab{display:inline-flex;align-items:center;gap:5px;flex:none;border:0;border-bottom:2px solid transparent;margin-bottom:-.5px;padding:6px 9px;background:0 0;color:var(--dsw-alias-label-secondary);font:inherit;font-size:12px;line-height:18px;cursor:pointer}",
      ".xok-tab:hover{color:var(--dsw-alias-label-primary)}",
      ".xok-tab[aria-selected=\"true\"]{color:var(--dsw-alias-label-primary);border-bottom-color:var(--dsw-alias-state-business-primary);font-weight:600}",
      ".xok-viewport{flex:1 1 auto;min-height:0;overflow-y:auto;overflow-x:hidden;overscroll-behavior:contain;scrollbar-gutter:stable;display:grid;gap:8px;align-content:start;min-width:0}",
      ".xok-orgCard{gap:10px;box-shadow:inset 2px 0 0 transparent}",
      ".xok-orgActive{box-shadow:inset 2px 0 0 var(--dsw-alias-state-success-primary)}",
      ".xok-orgHead{padding-bottom:8px;border-bottom:.5px solid var(--dsw-alias-border-l2)}",
      ".xok-orgName{gap:6px;min-width:0}",
      ".xok-orgName strong{font-size:14px;line-height:20px;overflow-wrap:anywhere}",
      ".xok-block{display:grid;gap:6px;min-width:0}",
      ".xok-blockHead{display:flex;align-items:center;justify-content:space-between;gap:6px 8px;flex-wrap:wrap;min-width:0}",
      ".xok-blockTitle{margin:0;font-size:12px;line-height:18px;font-weight:600;color:var(--dsw-alias-label-secondary)}",
      ".xok-formBox{display:grid;gap:8px;padding:9px 10px;border:.5px dashed var(--dsw-alias-border-l3);border-radius:var(--dsw-radius-md);background:var(--dsw-alias-bg-layer-2);min-width:0}",
      ".xok-formRow{display:grid;grid-template-columns:minmax(110px,.75fr) minmax(170px,1.25fr) auto;gap:8px;align-items:center;min-width:0}",
      ".xok-formRowAdmin{grid-template-columns:minmax(0,1fr) auto}",
      ".xok-formRowOrg{grid-template-columns:minmax(0,1fr) auto}",
      ".xok-formActions{display:flex;gap:4px;align-items:center;justify-content:flex-end;flex-wrap:wrap}",
      ".xok-keys{display:grid;gap:4px;min-width:0}",
      ".xok-key{display:flex;align-items:center;gap:6px;flex-wrap:wrap;min-width:0;padding:5px 8px;border:.5px solid var(--dsw-alias-border-l2);border-radius:var(--dsw-radius-md);background:var(--dsw-alias-bg-module-platform);box-sizing:border-box}",
      ".xok-keyActive{border-color:var(--dsw-alias-state-success-primary);background:var(--dsw-alias-appearance-selected-fill)}",
      ".xok-keyText{display:flex;align-items:center;gap:4px 7px;flex:1 1 160px;min-width:0;flex-wrap:wrap}",
      ".xok-keyName{font-size:12px;line-height:19px;overflow-wrap:anywhere}",
      ".xok-keyActions{display:flex;align-items:center;gap:2px;flex:none;flex-wrap:wrap;margin-left:auto}",
      ".xok-radio{flex:none;width:14px;height:14px;margin:0;accent-color:var(--dsw-alias-state-business-primary);cursor:pointer}",
      ".xok-radio:disabled{cursor:default}",
      ".xok-divider{height:.5px;background:var(--dsw-alias-border-l2);margin:2px 0}",
      ".xok-adminBar{display:flex;align-items:center;gap:6px 8px;flex-wrap:wrap;min-width:0}",
      ".xok-grow{flex:1 1 60px;min-width:0}",
      ".xok-confirm{display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap;padding:7px 9px;border:.5px solid var(--dsw-alias-state-warn-primary);border-radius:var(--dsw-radius-md);background:var(--dsw-alias-bg-layer-2);font-size:12px;line-height:18px;color:var(--dsw-alias-label-primary);min-width:0}",
      ".xok-confirmText{min-width:0;overflow-wrap:anywhere;flex:1 1 200px}",
      ".xok-billing{display:grid;gap:8px;min-width:0}",
      ".xok-metrics{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:6px;transition:opacity .18s ease;font-variant-numeric:tabular-nums}",
      ".xok-metricsBusy{opacity:.6}",
      ".xok-metric{border:.5px solid var(--dsw-alias-border-l2);border-radius:var(--dsw-radius-md);background:var(--dsw-alias-bg-layer-2);padding:7px 9px;display:grid;gap:1px;min-width:0}",
      ".xok-metricLabel{font-size:11px;line-height:16px;color:var(--dsw-alias-label-secondary)}",
      ".xok-metricValue{font-size:17px;line-height:23px;font-weight:600;overflow-wrap:anywhere;font-variant-numeric:tabular-nums}",
      ".xok-metricSub{font-size:10px;line-height:15px;color:var(--dsw-alias-label-secondary);overflow-wrap:anywhere}",
      ".xok-details{border:.5px solid var(--dsw-alias-border-l2);border-radius:var(--dsw-radius-md);background:var(--dsw-alias-bg-layer-2);overflow:hidden;min-width:0}",
      ".xok-summary{display:flex;align-items:center;gap:6px;padding:7px 9px;color:var(--dsw-alias-label-secondary);font-size:12px;font-weight:500;cursor:pointer;list-style:none;user-select:none}",
      ".xok-summary::-webkit-details-marker{display:none}",
      ".xok-summary:hover{background:var(--dsw-alias-interactive-bg-hover)}",
      ".xok-chev{display:inline-block;transition:transform .16s ease;font-size:10px}",
      ".xok-details[open] .xok-chev{transform:rotate(90deg)}",
      ".xok-tableWrap{overflow-x:auto;overflow-y:hidden;border-top:.5px solid var(--dsw-alias-border-l2)}",
      ".xok-table{width:100%;min-width:560px;border-collapse:collapse;table-layout:fixed;font-size:11px;line-height:18px;font-variant-numeric:tabular-nums}",
      ".xok-table th,.xok-table td{padding:6px 9px;text-align:left;border-bottom:.5px solid var(--dsw-alias-border-l2);overflow-wrap:anywhere}",
      ".xok-table tr:last-child td{border-bottom:0}",
      ".xok-table th{color:var(--dsw-alias-label-secondary);font-weight:500}",
      ".xok-num{text-align:right}",
      ".xok-billingFoot{display:flex;align-items:center;justify-content:space-between;gap:6px 10px;flex-wrap:wrap;min-width:0}",
      ".xok-filter{display:inline-flex;align-items:center;gap:6px;font-size:11px;line-height:18px;color:var(--dsw-alias-label-secondary)}",
      ".xok-select{height:26px;border:.5px solid var(--dsw-alias-border-l3);border-radius:var(--dsw-radius-md);background:var(--dsw-alias-bg-base);color:var(--dsw-alias-label-primary);font:inherit;font-size:11px;padding:0 4px}",
      ".xok-external{color:var(--dsw-alias-state-business-primary);text-decoration:none}",
      ".xok-external:hover{text-decoration:underline}",
      ".xok-steps{display:grid;gap:6px;margin:0;padding:0;list-style:none}",
      ".xok-step{display:flex;align-items:flex-start;gap:8px;font-size:12px;line-height:19px}",
      ".xok-stepNum{display:inline-grid;place-items:center;flex:none;width:18px;height:18px;border-radius:50%;background:var(--dsw-alias-bg-module-platform);color:var(--dsw-alias-label-secondary);font-size:10px;font-weight:600;margin-top:1px}",
      ".xok-empty{gap:8px}",
      ".xok-skeleton{height:64px;border-radius:var(--dsw-radius-lg);background:var(--dsw-alias-bg-layer-1);animation:xok-pulse 1.4s ease-in-out infinite}",
      ".xok-skeletonTitle{height:24px;width:160px;border-radius:var(--dsw-radius-md)}",
      "@keyframes xok-pulse{0%,100%{opacity:1}50%{opacity:.55}}",
      "@media (max-width:640px){.xok-formRow,.xok-formRowAdmin,.xok-formRowOrg{grid-template-columns:minmax(0,1fr)}.xok-formActions{justify-content:flex-start}.xok-metrics{grid-template-columns:minmax(0,1fr)}}",
      "@media (prefers-reduced-motion:reduce){.xok-skeleton{animation:none}.xok-metrics,.xok-chev{transition:none}}",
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

    function formatTime(value) {
      if (typeof value !== "string" || value.length === 0) return "—";
      const date = new Date(value);
      return Number.isNaN(date.getTime()) ? "—" : date.toLocaleString("zh-CN");
    }

    function formatUnix(value) {
      const number = Number(value);
      return Number.isFinite(number) && number > 0 ? new Date(number * 1000).toLocaleString("zh-CN") : "—";
    }

    function recentRange(value) {
      if (value === "all") return null;
      const now = new Date();
      const today = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
      const day = 86400000;
      if (value === "today") return { from: today, to: null };
      if (value === "yesterday") return { from: today - day, to: today };
      if (value === "week") {
        const mondayOffset = (new Date(today).getDay() + 6) % 7;
        return { from: today - mondayOffset * day, to: null };
      }
      if (value === "month") return { from: new Date(now.getFullYear(), now.getMonth(), 1).getTime(), to: null };
      const days = Number(value);
      return Number.isFinite(days) ? { from: today - (days - 1) * day, to: null } : null;
    }

    function billingErrorTitle(error) {
      if (error?.code === "rate_limited") return "OpenAI 管理接口暂时限流";
      if (error?.code === "local_rate_limited") return "用量查询已自动限频";
      if (error?.code === "insufficient_quota") return "组织额度或余额不足";
      if (error?.code === "admin_key_invalid") return "Admin key 无效，或没有读用量的权限";
      return "用量读取失败";
    }

    function rowName(row) {
      const base = row.label || row.redactedValue || row.apiKeyId || "未归属";
      if (row.match === "ambiguous") return base + "（后缀重复）";
      if (row.match === "unmatched") return base + "（未匹配）";
      return base;
    }

    function rowLimit(row) {
      return row.spendLimit ? formatMoney(row.spendLimit.amount, row.spendLimit.currency) : "—";
    }

    function Section() {
      const [state, setState] = useState(null);
      const [loading, setLoading] = useState(true);
      const [busy, setBusy] = useState("");
      const busyRef = useRef("");
      const [error, setError] = useState("");
      const [notice, setNotice] = useState("");
      const [selectedAccountId, setSelectedAccountId] = useState("");
      const [orgDraft, setOrgDraft] = useState("");
      const [orgForm, setOrgForm] = useState(false);
      const [renaming, setRenaming] = useState(false);
      const [renameDraft, setRenameDraft] = useState("");
      const [keyFormOpen, setKeyFormOpen] = useState(false);
      const [keyLabel, setKeyLabel] = useState("");
      const [keyValue, setKeyValue] = useState("");
      const [adminForm, setAdminForm] = useState("");
      const [adminValue, setAdminValue] = useState("");
      const [confirm, setConfirm] = useState("");
      const [billing, setBilling] = useState({});
      const [recentFilter, setRecentFilter] = useState("all");
      const loadSeq = useRef(0);

      function resetAccountDraft() {
        setRenaming(false);
        setRenameDraft("");
        setKeyFormOpen(false);
        setKeyLabel("");
        setKeyValue("");
        setAdminForm("");
        setAdminValue("");
        setConfirm("");
      }

      async function loadBilling(accountId, refresh = false) {
        const seq = loadSeq.current;
        setBilling((previous) => ({ ...previous, [accountId]: { ...(previous[accountId] || {}), loading: true } }));
        let result;
        try {
          result = await call("billing", refresh ? { accountId: accountId, refresh: true } : { accountId: accountId });
        } catch (failure) {
          result = { available: false, error: { code: "rpc_failed", message: String(failure?.message || failure) } };
        }
        if (seq !== loadSeq.current) return;
        setBilling((previous) => {
          const old = previous[accountId] || {};
          let nextEntry;
          if (result?.available) {
            nextEntry = { ...result, loading: false, error: null };
          } else if (result?.error) {
            nextEntry = {
              ...old,
              available: old.available === true,
              loading: false,
              error: result.error,
              ...(result.fetchedAt ? { fetchedAt: result.fetchedAt } : {}),
            };
          } else {
            nextEntry = { ...old, available: false, loading: false, error: null };
          }
          return { ...previous, [accountId]: nextEntry };
        });
      }

      async function load() {
        const seq = ++loadSeq.current;
        setLoading(true);
        setError("");
        setNotice("");
        try {
          const next = await call("state", { billingSnapshots: true });
          if (seq !== loadSeq.current) return;
          setState(next);
          const list = next.accounts || [];
          const activeId = (next.keys || []).find((key) => key.active)?.accountId || "";
          setSelectedAccountId((current) => {
            if (list.some((account) => account.id === current)) return current;
            if (list.some((account) => account.id === activeId)) return activeId;
            return list[0]?.id || "";
          });
          const entries = {};
          const refreshIds = [];
          for (const account of list) {
            if (account.adminKeyConfigured !== true) continue;
            const snapshot = next.billingSnapshots?.[account.id];
            if (snapshot) {
              const loadingEntry = snapshot.stale === true;
              entries[account.id] = { ...snapshot, available: true, loading: loadingEntry };
              if (loadingEntry) refreshIds.push(account.id);
            } else {
              entries[account.id] = { loading: true };
              refreshIds.push(account.id);
            }
          }
          setBilling(entries);
          for (const id of refreshIds) void loadBilling(id);
        } catch (failure) {
          if (seq === loadSeq.current) setError(L.loadFailed + String(failure?.message || failure));
        } finally {
          if (seq === loadSeq.current) setLoading(false);
        }
      }

      useEffect(() => {
        void load();
        return () => { loadSeq.current += 1; };
      }, []);

      async function run(key, action) {
        if (busyRef.current) return;
        busyRef.current = key;
        setBusy(key);
        setError("");
        setNotice("");
        setConfirm("");
        try {
          const message = await action();
          if (message) setNotice(message);
        } catch (failure) {
          setError(String(failure?.message || failure));
        } finally {
          busyRef.current = "";
          setBusy("");
        }
      }

      function selectAccount(accountId) {
        if (accountId === selectedAccountId) return;
        setSelectedAccountId(accountId);
        resetAccountDraft();
        const account = (state?.accounts || []).find((entry) => entry.id === accountId);
        if (account?.adminKeyConfigured === true && !billing[accountId] && !billing[accountId]?.loading) {
          void loadBilling(accountId);
        }
      }

      function onOrgTabKeydown(event) {
        const list = state?.accounts || [];
        if (list.length === 0) return;
        const buttons = Array.from(event.currentTarget.querySelectorAll("[role=tab]"));
        const index = buttons.indexOf(event.target);
        if (index < 0) return;
        let next = -1;
        if (event.key === "ArrowRight") next = (index + 1) % list.length;
        else if (event.key === "ArrowLeft") next = (index - 1 + list.length) % list.length;
        else if (event.key === "Home") next = 0;
        else if (event.key === "End") next = list.length - 1;
        if (next < 0) return;
        event.preventDefault();
        selectAccount(list[next].id);
        buttons[next]?.focus();
      }

      async function addAccount() {
        const label = orgDraft.trim();
        if (!label) return;
        await run("add-account", async () => {
          const added = await call("addAccount", { label: label });
          setState(added.state);
          setSelectedAccountId(added.accountId);
          resetAccountDraft();
          setOrgDraft("");
          setOrgForm(false);
          return L.addedOrg;
        });
      }

      async function renameAccount(account) {
        const label = renameDraft.trim();
        if (!label || label === account.label) return;
        await run("rename-account", async () => {
          setState(await call("renameAccount", { accountId: account.id, label: label }));
          setRenaming(false);
          setRenameDraft("");
          return L.renamed;
        });
      }

      async function removeAccount(account) {
        await run("remove-account:" + account.id, async () => {
          const next = await call("removeAccount", { accountId: account.id });
          setState(next);
          setBilling((previous) => {
            const copy = { ...previous };
            delete copy[account.id];
            return copy;
          });
          resetAccountDraft();
          const list = next.accounts || [];
          const activeId = (next.keys || []).find((key) => key.active)?.accountId || "";
          setSelectedAccountId((current) => {
            if (list.some((entry) => entry.id === current)) return current;
            if (list.some((entry) => entry.id === activeId)) return activeId;
            return list[0]?.id || "";
          });
          return L.removedOrg;
        });
      }

      async function bindKey(account) {
        const key = String(keyValue || "").trim();
        if (!key) return;
        await run("key:" + account.id, async () => {
          const added = await call("addKey", { accountId: account.id, label: keyLabel, key: key });
          setState(added.state);
          setKeyLabel("");
          setKeyValue("");
          setKeyFormOpen(false);
          const ownKeys = (added.state.keys || []).filter((row) => row.accountId === account.id);
          if (ownKeys.length === 1 && added.state.target?.writable) {
            try {
              setState(await call("activateKey", { keyId: added.keyId }));
              return L.boundFirst;
            } catch (failure) {
              setError(L.activateFailed + String(failure?.message || failure));
              return "";
            }
          }
          return L.boundKey;
        });
      }

      async function selectKey(key) {
        if (key.active || !state?.target?.writable) return;
        await run("activate-key:" + key.id, async () => {
          setState(await call("activateKey", { keyId: key.id }));
          return L.activated + key.label;
        });
      }

      async function restoreOriginal() {
        await run("restore-original", async () => {
          setState(await call("restoreOriginal"));
          return L.restored;
        });
      }

      async function removeKey(key) {
        await run("remove-key:" + key.id, async () => {
          setState(await call("removeKey", { keyId: key.id }));
          return L.removedKey;
        });
      }

      async function bindAdmin(account) {
        const key = String(adminValue || "").trim();
        if (!key) return;
        await run("admin:" + account.id, async () => {
          setState(await call("setAdminKey", { accountId: account.id, key: key }));
          setAdminValue("");
          setAdminForm("");
          await loadBilling(account.id, true);
          return L.boundAdmin;
        });
      }

      async function clearAdmin(account) {
        await run("admin-clear:" + account.id, async () => {
          setState(await call("clearAdminKey", { accountId: account.id }));
          setBilling((previous) => {
            const copy = { ...previous };
            delete copy[account.id];
            return copy;
          });
          setAdminForm("");
          setAdminValue("");
          return L.clearedAdmin;
        });
      }

      const header = e("div", { className: "xok-head" },
        e("h2", { className: "xok-title" }, L.title),
        e("p", { className: "xok-muted" }, L.intro),
      );
      const style = e("style", null, CSS);

      if (state === null) {
        if (loading) {
          return e("section", { className: "xok-section", "aria-busy": "true" },
            style, header,
            e("div", { className: "xok-skeleton xok-skeletonTitle" }),
            e("div", { className: "xok-skeleton" }),
            e("p", { className: "xok-muted", role: "status" }, L.loading),
          );
        }
        return e("section", { className: "xok-section" },
          style, header,
          e("p", { className: "xok-notice", role: "alert" }, error || L.loadFailed + "未知原因"),
          e("div", { className: "xok-row" },
            e("button", { type: "button", className: "xok-button xok-buttonPrimary", onClick: load }, L.retry),
          ),
        );
      }

      const accounts = state.accounts || [];
      const keys = state.keys || [];
      const target = state.target || {};
      const activeKey = keys.find((key) => key.active) || null;
      const activeAccountId = activeKey?.accountId || null;
      const activeAccount = accounts.find((account) => account.id === activeAccountId) || null;
      const selectedAccount = accounts.find((account) => account.id === selectedAccountId) || activeAccount || accounts[0] || null;
      const accountKeys = (accountId) => keys.filter((key) => key.accountId === accountId);
      const hasAdmin = (account) => account.adminKeyConfigured === true;
      const isBusy = (key) => busy === key;
      const anyBusy = Boolean(busy);

      function visibleRows(accountId) {
        const rows = billing[accountId]?.rows || [];
        const range = recentRange(recentFilter);
        if (range === null) return rows;
        return rows.filter((row) => {
          const usedAt = Number(row.lastUsedAt) * 1000;
          return Number.isFinite(usedAt) && usedAt >= range.from && (range.to === null || usedAt < range.to);
        });
      }

      function confirmBar(confirmKey, text, confirmLabel, busyKey, action) {
        if (confirm !== confirmKey) return null;
        return e("div", { className: "xok-confirm", role: "group", "aria-label": text },
          e("span", { className: "xok-confirmText" }, text),
          e("div", { className: "xok-row" },
            e("button", {
              type: "button",
              className: "xok-button xok-buttonDangerSolid xok-buttonSmall",
              disabled: anyBusy,
              onClick: action,
            }, isBusy(busyKey) ? L.busy : confirmLabel),
            e("button", {
              type: "button",
              className: "xok-button xok-buttonText xok-buttonSmall",
              disabled: anyBusy,
              onClick: () => setConfirm(""),
            }, L.cancel),
          ),
        );
      }

      function note(kind, title, message, code) {
        return e("div", { className: "xok-notice " + kind, role: "alert" },
          e("div", { className: "xok-noticeBody" },
            title ? e("span", { className: "xok-noticeTitle" }, title) : null,
            e("span", null, message),
            code === "insufficient_quota"
              ? e("a", { className: "xok-external", href: BILLING_URL, target: "_blank", rel: "noopener noreferrer" }, "前往 OpenAI Billing 查看")
              : null,
          ),
        );
      }

      function metric(label, value, sub) {
        return e("div", { className: "xok-metric", key: label },
          e("span", { className: "xok-metricLabel" }, label),
          e("strong", { className: "xok-metricValue" }, value),
          sub ? e("span", { className: "xok-metricSub" }, sub) : null,
        );
      }

      function renderOrganization(account) {
        const ownKeys = accountKeys(account.id);
        const adminConfigured = hasAdmin(account);
        const replacing = adminForm === "replace";
        const bindingAdmin = adminForm === "bind";
        const entry = billing[account.id] || {};
        const hasSnapshot = Boolean(entry && (entry.available || entry.error));
        const rows = visibleRows(account.id);
        const range = recentFilter !== "all";
        const deleteKey = keys.find((key) => confirm === "remove-key:" + key.id) || null;
        return e("section", {
          className: "xok-card xok-orgCard" + (activeAccountId === account.id ? " xok-orgActive" : ""),
          role: "tabpanel",
          "aria-label": account.label,
        },
          e("div", { className: "xok-row xok-spread xok-orgHead" },
            e("div", { className: "xok-row xok-orgName" },
              e("span", { className: "xok-dot" + (activeAccountId === account.id ? " xok-dotOn" : ""), "aria-hidden": "true" }),
              e("strong", null, account.label),
              activeAccountId === account.id ? e("span", { className: "xok-tag xok-tagSuccess" }, L.activeTag) : null,
            ),
            e("div", { className: "xok-row" },
              e("button", {
                type: "button",
                className: "xok-button xok-buttonText xok-buttonSmall",
                disabled: anyBusy,
                onClick: () => { setRenameDraft(account.label); setRenaming(true); setConfirm(""); },
              }, L.rename),
              e("button", {
                type: "button",
                className: "xok-button xok-buttonDanger xok-buttonSmall",
                disabled: anyBusy || ownKeys.length > 0,
                title: ownKeys.length > 0 ? L.orgDeleteTip : L.removeOrg,
                onClick: () => setConfirm("remove-account:" + account.id),
              }, L.removeOrg),
            ),
          ),
          renaming ? e("form", {
            className: "xok-formBox xok-formRow xok-formRowOrg",
            onSubmit: (event) => { event.preventDefault(); void renameAccount(account); },
          },
            e("input", {
              className: "xok-input",
              value: renameDraft,
              name: "organizationName",
              maxLength: 80,
              disabled: anyBusy,
              "aria-label": L.org,
              placeholder: L.orgPlaceholder,
              onChange: (event) => setRenameDraft(event.target.value),
            }),
            e("div", { className: "xok-formActions" },
              e("button", { type: "submit", className: "xok-button xok-buttonPrimary xok-buttonSmall", disabled: anyBusy || !renameDraft.trim() || renameDraft.trim() === account.label }, isBusy("rename-account") ? L.busy : L.saveName),
              e("button", { type: "button", className: "xok-button xok-buttonText xok-buttonSmall", disabled: anyBusy, onClick: () => { setRenaming(false); setRenameDraft(""); } }, L.cancel),
            ),
          ) : null,
          confirmBar("remove-account:" + account.id, L.confirmRemoveOrg + account.label + L.confirmRemoveOrgEnd, L.delete, "remove-account:" + account.id, () => { void removeAccount(account); }),

          e("div", { className: "xok-block" },
            e("div", { className: "xok-blockHead" },
              e("h3", { className: "xok-blockTitle" }, L.convKeys),
              ownKeys.length > 0 ? e("button", {
                type: "button",
                className: "xok-button xok-buttonText xok-buttonSmall",
                "aria-expanded": keyFormOpen ? "true" : "false",
                onClick: () => { setKeyFormOpen((open) => !open); setKeyLabel(""); setKeyValue(""); },
              }, keyFormOpen ? L.collapse : L.bindKey) : null,
            ),
            ownKeys.length === 0 ? e("p", { className: "xok-muted" }, L.noKey + " " + (target.writable ? L.firstAuto : L.firstReadonly)) : null,
            ownKeys.length > 0 ? e("div", { className: "xok-keys" },
              ownKeys.map((key) => e("div", { className: key.active ? "xok-key xok-keyActive" : "xok-key", key: key.id },
                e("input", {
                  className: "xok-radio",
                  type: "radio",
                  name: "xok-active-key",
                  checked: key.active === true,
                  disabled: anyBusy || loading || target.writable !== true,
                  title: key.active ? L.activeTag : (target.writable !== true ? L.readonlyTip : L.setActive),
                  "aria-label": L.setActive + "：" + key.label,
                  onChange: () => { void selectKey(key); },
                }),
                e("span", { className: "xok-keyText" },
                  e("span", { className: "xok-keyName" }, key.label),
                  e("code", { className: "xok-code" }, "sk-..." + key.last4),
                  key.active ? e("span", { className: "xok-tag xok-tagSuccess" }, L.activeTag) : null,
                ),
                e("div", { className: "xok-keyActions" },
                  e("button", {
                    type: "button",
                    className: "xok-button xok-buttonDanger xok-buttonSmall",
                    disabled: anyBusy || key.active,
                    title: key.active ? L.activeDeleteTip : L.delete,
                    onClick: () => setConfirm("remove-key:" + key.id),
                  }, L.delete),
                ),
              )),
            ) : null,
            deleteKey ? confirmBar("remove-key:" + deleteKey.id, L.confirmRemoveKey + deleteKey.label + L.confirmRemoveKeyEnd, L.delete, "remove-key:" + deleteKey.id, () => { void removeKey(deleteKey); }) : null,
            (ownKeys.length === 0 || keyFormOpen) ? e("form", {
              className: "xok-formBox xok-formRow",
              onSubmit: (event) => { event.preventDefault(); void bindKey(account); },
            },
              e("input", {
                className: "xok-input",
                placeholder: L.keyPlaceholder,
                name: "keyLabel",
                maxLength: 80,
                "aria-label": "Key 备注",
                value: keyLabel,
                disabled: anyBusy,
                onChange: (event) => setKeyLabel(event.target.value),
              }),
              e("input", {
                className: "xok-input",
                type: "password",
                placeholder: L.keySecret,
                name: "apiKey",
                "aria-label": "对话 API Key",
                autoComplete: "new-password",
                value: keyValue,
                disabled: anyBusy,
                onChange: (event) => setKeyValue(event.target.value),
              }),
              e("div", { className: "xok-formActions" },
                e("button", { type: "submit", className: "xok-button xok-buttonPrimary xok-buttonSmall", disabled: anyBusy || keyValue.trim() === "" }, isBusy("key:" + account.id) ? L.addingKey : L.bindKey),
                ownKeys.length > 0 ? e("button", { type: "button", className: "xok-button xok-buttonText xok-buttonSmall", disabled: anyBusy, onClick: () => { setKeyFormOpen(false); setKeyLabel(""); setKeyValue(""); } }, L.cancel) : null,
              ),
            ) : null,
          ),

          e("div", { className: "xok-divider" }),
          e("div", { className: "xok-block" },
            e("div", { className: "xok-blockHead" },
              e("h3", { className: "xok-blockTitle" }, L.adminTitle),
              !adminConfigured && !bindingAdmin ? e("button", {
                type: "button",
                className: "xok-button xok-buttonText xok-buttonSmall",
                disabled: anyBusy,
                onClick: () => { setAdminForm("bind"); setAdminValue(""); },
              }, L.bindAdmin) : null,
            ),
            !adminConfigured ? e("p", { className: "xok-muted" }, L.adminHint) : null,
            adminConfigured ? e("div", { className: "xok-adminBar" },
              e("code", { className: "xok-code xok-codeStrong" }, shortMask(account.adminKeyMasked)),
              e("span", { className: "xok-tag xok-tagSuccess" }, L.bound),
              e("span", { className: "xok-grow" }),
              e("button", {
                type: "button",
                className: "xok-button xok-buttonSmall",
                disabled: anyBusy || entry.loading === true,
                onClick: () => { void loadBilling(account.id, true); },
              }, entry.loading === true ? L.refreshing : L.refreshUsage),
              e("button", {
                type: "button",
                className: "xok-button xok-buttonText xok-buttonSmall",
                disabled: anyBusy,
                "aria-expanded": replacing ? "true" : "false",
                onClick: () => { setAdminForm(replacing ? "" : "replace"); setAdminValue(""); setConfirm(""); },
              }, replacing ? L.collapse : L.replace),
              e("button", {
                type: "button",
                className: "xok-button xok-buttonDanger xok-buttonSmall",
                disabled: anyBusy,
                onClick: () => setConfirm("clear-admin:" + account.id),
              }, L.clear),
            ) : null,
            confirmBar("clear-admin:" + account.id, L.confirmClearAdmin, L.clearAdmin, "admin-clear:" + account.id, () => { void clearAdmin(account); }),
            adminConfigured && replacing ? e("form", {
              className: "xok-formBox xok-formRow xok-formRowAdmin",
              onSubmit: (event) => { event.preventDefault(); void bindAdmin(account); },
            },
              e("input", {
                className: "xok-input",
                type: "password",
                placeholder: L.adminPlaceholder,
                name: "adminKey",
                "aria-label": "Admin key",
                autoComplete: "new-password",
                value: adminValue,
                disabled: anyBusy,
                onChange: (event) => setAdminValue(event.target.value),
              }),
              e("div", { className: "xok-formActions" },
                e("button", { type: "submit", className: "xok-button xok-buttonPrimary xok-buttonSmall", disabled: anyBusy || adminValue.trim() === "" }, isBusy("admin:" + account.id) ? L.busy : L.updateAdmin),
                e("button", { type: "button", className: "xok-button xok-buttonText xok-buttonSmall", disabled: anyBusy, onClick: () => { setAdminForm(""); setAdminValue(""); } }, L.cancel),
              ),
            ) : null,
            !adminConfigured && bindingAdmin ? e("form", {
              className: "xok-formBox xok-formRow xok-formRowAdmin",
              onSubmit: (event) => { event.preventDefault(); void bindAdmin(account); },
            },
              e("input", {
                className: "xok-input",
                type: "password",
                placeholder: L.adminPlaceholder,
                name: "adminKey",
                "aria-label": "Admin key",
                autoComplete: "new-password",
                value: adminValue,
                disabled: anyBusy,
                onChange: (event) => setAdminValue(event.target.value),
              }),
              e("div", { className: "xok-formActions" },
                e("button", { type: "submit", className: "xok-button xok-buttonPrimary xok-buttonSmall", disabled: anyBusy || adminValue.trim() === "" }, isBusy("admin:" + account.id) ? L.busy : L.bindAdmin),
                e("button", { type: "button", className: "xok-button xok-buttonText xok-buttonSmall", disabled: anyBusy, onClick: () => { setAdminForm(""); setAdminValue(""); } }, L.cancel),
              ),
            ) : null,
            adminConfigured ? e("div", { className: "xok-billing" },
              entry.error ? note("xok-noticeWarn", billingErrorTitle(entry.error), entry.error.message, entry.error.code) : null,
              entry.loading && !hasSnapshot ? e("p", { className: "xok-muted" }, L.usageLoading) : null,
              entry.available ? e("div", null,
                e("div", { className: "xok-metrics" + (entry.loading ? " xok-metricsBusy" : "") },
                  metric(L.cost, formatMoney(entry.totalCost, entry.currency)),
                  metric(L.tokens, formatCount(Number(entry.inputTokens || 0) + Number(entry.outputTokens || 0)), L.input + " " + formatCount(entry.inputTokens) + " · " + L.output + " " + formatCount(entry.outputTokens)),
                  metric(L.requests, formatCount(entry.requests)),
                ),
                entry.mappingError ? e("p", { className: "xok-muted" }, L.mapping + entry.mappingError + L.mappingEnd) : null,
                rows.length > 0 ? e("details", { className: "xok-details" },
                  e("summary", { className: "xok-summary" },
                    e("span", { className: "xok-chev", "aria-hidden": "true" }, "▸"),
                    L.detail + rows.length + L.detailEnd,
                  ),
                  e("div", { className: "xok-tableWrap" },
                    e("table", { className: "xok-table" },
                      e("colgroup", null,
                        e("col", { style: { width: "28%" } }),
                        e("col", { style: { width: "14%" } }),
                        e("col", { style: { width: "26%" } }),
                        e("col", { style: { width: "16%" } }),
                        e("col", { style: { width: "16%" } }),
                      ),
                      e("thead", null, e("tr", null,
                        e("th", null, L.colKey),
                        e("th", { className: "xok-num" }, L.colCost),
                        e("th", null, L.colTokens),
                        e("th", { className: "xok-num" }, L.colLimit),
                        e("th", { className: "xok-num" }, L.colUsed),
                      )),
                      e("tbody", null, rows.map((row) => e("tr", { key: row.storedKeyId || row.apiKeyId || rowName(row) },
                        e("td", null, rowName(row)),
                        e("td", { className: "xok-num" }, formatMoney(row.cost, entry.currency)),
                        e("td", null, formatCount(row.inputTokens) + " in / " + formatCount(row.outputTokens) + " out"),
                        e("td", { className: "xok-num" }, rowLimit(row)),
                        e("td", { className: "xok-num" }, formatUnix(row.lastUsedAt)),
                      ))),
                    ),
                  ),
                ) : e("p", { className: "xok-muted" }, range ? L.noRowsRange : L.noRows),
                e("div", { className: "xok-billingFoot" },
                  e("p", { className: "xok-muted" }, L.updated + formatTime(entry.fetchedAt) + L.utc),
                  e("label", { className: "xok-filter" }, L.recentLabel,
                    e("select", {
                      className: "xok-select",
                      name: "recentFilter",
                      value: recentFilter,
                      "aria-label": "按最近使用时间筛选",
                      onChange: (event) => setRecentFilter(event.target.value),
                    }, RECENT_OPTIONS.map(([value, label]) => e("option", { key: value, value: value }, label))),
                  ),
                ),
              ) : null,
              !entry.loading && !entry.error && !entry.available ? e("p", { className: "xok-muted" }, L.usageEmpty) : null,
              e("p", { className: "xok-muted" }, L.billingNote,
                e("a", { className: "xok-external", href: BILLING_URL, target: "_blank", rel: "noopener noreferrer" }, L.billingLink),
                "。",
              ),
            ) : null,
          ),
        );
      }

      return e("section", { className: "xok-section", "aria-busy": loading || anyBusy ? "true" : "false" },
        style, header,
        error ? e("div", { className: "xok-notice", role: "alert" },
          e("span", { className: "xok-noticeBody" }, error),
          e("button", { type: "button", className: "xok-button xok-buttonText xok-buttonSmall", onClick: () => setError("") }, L.close),
        ) : null,
        notice ? e("div", { className: "xok-notice xok-noticeOk", role: "status" }, notice) : null,

        e("div", { className: "xok-card" },
          e("div", { className: "xok-row xok-spread" },
            e("div", { className: "xok-row xok-current" },
              e("span", { className: "xok-dot" + (activeKey ? " xok-dotOn" : ""), "aria-hidden": "true" }),
              e("span", { className: "xok-muted" }, L.active),
              activeKey ? e("strong", { className: "xok-name" }, (activeAccount ? activeAccount.label + " · " : "") + activeKey.label) : null,
              activeKey ? e("code", { className: "xok-code" }, "sk-..." + activeKey.last4) : null,
              !activeKey && target.configured ? e("span", { className: "xok-muted" }, L.external) : null,
              !activeKey && target.configured && target.masked ? e("code", { className: "xok-code" }, shortMask(target.masked)) : null,
              !activeKey && !target.configured ? e("span", { className: "xok-muted" }, L.none) : null,
              activeKey && activeAccount && selectedAccount && activeAccount.id !== selectedAccount.id ? e("button", {
                type: "button",
                className: "xok-button xok-buttonText xok-buttonSmall",
                onClick: () => selectAccount(activeAccount.id),
              }, L.locate) : null,
            ),
            state.original?.configured && confirm !== "restore-original" ? e("button", {
              type: "button",
              className: "xok-button xok-buttonText xok-buttonSmall",
              disabled: anyBusy,
              title: L.originalTip + shortMask(state.original.masked),
              onClick: () => setConfirm("restore-original"),
            }, L.restore) : null,
          ),
          confirmBar("restore-original", L.confirmRestore + shortMask(state.original?.masked) + L.confirmRestoreEnd, L.restore, "restore-original", () => { void restoreOriginal(); }),
          e("div", { className: "xok-row xok-spread" },
            e("div", { className: "xok-row" },
              e("span", { className: "xok-pill", title: L.targetTip },
                e("span", { className: "xok-muted" }, L.target),
                e("code", { className: "xok-code" }, state.targetRef),
              ),
              e("span", { className: "xok-tag" + (target.configured ? " xok-tagSuccess" : " xok-tagMuted") }, target.configured ? L.configured : L.missing),
              e("span", { className: "xok-tag xok-tagMuted" }, target.writable ? L.writable : L.readonly),
            ),
            e("button", {
              type: "button",
              className: "xok-button xok-buttonSmall",
              disabled: loading || anyBusy,
              "aria-label": "刷新 Key 状态",
              onClick: load,
            }, loading ? L.refreshing : L.refresh),
          ),
          !target.configured || !target.writable ? e("p", { className: "xok-muted" }, L.setup) : null,
        ),

        accounts.length > 0 ? e("div", { className: "xok-orgBar" },
          e("div", { className: "xok-tabs", role: "tablist", "aria-label": L.org, onKeyDown: onOrgTabKeydown },
            accounts.map((account) => e("button", {
              key: account.id,
              type: "button",
              role: "tab",
              className: "xok-tab",
              "aria-selected": selectedAccount?.id === account.id ? "true" : "false",
              tabIndex: selectedAccount?.id === account.id ? 0 : -1,
              onClick: () => selectAccount(account.id),
            },
              activeAccountId === account.id ? e("span", { className: "xok-dot xok-dotOn", "aria-hidden": "true" }) : null,
              account.label,
            )),
          ),
          e("button", {
            type: "button",
            className: "xok-button xok-buttonSmall",
            "aria-expanded": orgForm ? "true" : "false",
            onClick: () => { setOrgForm((open) => !open); setOrgDraft(""); },
          }, orgForm ? L.collapse : "+ " + L.addOrg),
        ) : null,

        e("div", { className: "xok-viewport" },
          (accounts.length === 0 || orgForm) ? e("form", {
            className: "xok-formBox xok-formRow xok-formRowOrg",
            onSubmit: (event) => { event.preventDefault(); void addAccount(); },
          },
            e("input", {
              className: "xok-input",
              value: orgDraft,
              maxLength: 80,
              placeholder: L.orgPlaceholder,
              name: "organizationName",
              "aria-label": L.org,
              onChange: (event) => setOrgDraft(event.target.value),
            }),
            e("div", { className: "xok-formActions" },
              e("button", { type: "submit", className: "xok-button xok-buttonPrimary xok-buttonSmall", disabled: anyBusy || orgDraft.trim() === "" }, isBusy("add-account") ? L.busy : "+ " + L.addOrg),
              accounts.length > 0 ? e("button", { type: "button", className: "xok-button xok-buttonText xok-buttonSmall", disabled: anyBusy, onClick: () => { setOrgForm(false); setOrgDraft(""); } }, L.cancel) : null,
            ),
          ) : null,
          accounts.length === 0 ? e("div", { className: "xok-card xok-empty" },
            e("strong", { className: "xok-name" }, L.emptyTitle),
            e("ol", { className: "xok-steps" }, L.steps.map((step, index) => e("li", { className: "xok-step", key: step },
              e("span", { className: "xok-stepNum", "aria-hidden": "true" }, index + 1),
              e("span", null, step),
            ))),
          ) : selectedAccount ? renderOrganization(selectedAccount) : null,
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
