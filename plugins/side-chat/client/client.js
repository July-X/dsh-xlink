/**
 * dsh-xlink 侧边提问与会话转正（工作台浏览器客户端模块）。
 *
 * 严格遵守 DSH 客户端模块方言：
 * - 单文件自包含，无顶层 ESM import，无相对 require；
 * - 无任何 factory 外部的顶层 const / let / class（保证 client-hmr 安全重求值）；
 * - 模型路由只调 `/api/xlink-side-chat` 的 `selectModel`，绝不调用 Remote `session/selectModel`。
 */
window.__ModuleLoader__.load({
  id: 'xlink-side-chat',
  factory: (require) => {
    const React = require('react');
    const {
      Button, IconChevronDownOutlineRegular, IconChevronRightOutlineRegular, IconStopFillRegular,
      MarkdownText, Menu, PermissionIconWorkspaceWriteMedium, Tooltip, UserMessageBubble, UserTextRun, useClipboardCopy,
    } = require('@deepseek-ai/dsh-client-ui-primitives/client');
    const e = React.createElement;
    const SideComposer = React.createContext(null);
    const SideTranscript = React.createContext(false);
    const MARKDOWN_LABELS = { footnotes: '脚注', code: { copyLabel: '复制代码', copiedLabel: '已复制' } };

    const TAB_ID = 'xlink-side-chat';
    const TAB_KIND = 'xlink-side-chat';
    const TAB_PAGE_PREFIX = `sidebar://${TAB_KIND}/`;
    const TAB_RESOURCE_PREFIX = `dsh-resource://${TAB_KIND}/`;
    const THREAD_ID = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/u;
    const TRANSCRIPT_SLOT = 'xlink.side-chat.transcript';
    const GEMINI_SETUP_SLOT = 'xlink.side-chat.gemini-setup';
    const SENT_QUOTES_NODE = 'xlink-side-chat-quotes';
    const SIDE_CHAT_PRESET_ID = 'xlink-side-chat';
    const GEMINI_PROVIDER = 'xlink-antigravity-native';
    const NO_COMPOSER_BLOCK = { subscribe: () => () => {}, getSnapshot: () => undefined };
    const ROUTE_PATH = '/api/xlink-side-chat';
    const STYLE_ID = 'xlink-side-chat-style';
    const MAX_QUOTE_BYTES = 8 * 1024;
    const MAX_TOTAL_QUOTES_BYTES = 24 * 1024;
    const MAX_DRAFT_BYTES = 32 * 1024;
    const MAX_QUOTE_COUNT = 50;
    const MAX_QUOTE_WRAPPER_BYTES = 2 * 1024;
    const MAX_PROMPT_BYTES = MAX_DRAFT_BYTES + MAX_TOTAL_QUOTES_BYTES + MAX_QUOTE_WRAPPER_BYTES;
    const SIDE_TEXT_ONLY = '侧聊命令仅接收文本。请先移除附件，或从侧聊输入问题。';
    const KNOWN_PROMOTE_FAILURES = new Set([
      'side-chat/session-running',
      'session/fork-unavailable',
      'side-chat/not-side-chat',
      'side-chat/parent-mismatch',
      'side-chat/discarded',
      'side-chat/archived',
      'gateway/bad-request',
    ]);

    const CSS_TEXT = `
      .xsc-open-btn {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        padding: 4px 9px;
        border-radius: 7px;
        border: 1px solid color-mix(in srgb, currentColor 16%, transparent);
        background: transparent;
        color: inherit;
        font-size: 12px;
        line-height: 1.2;
        cursor: pointer;
        white-space: nowrap;
      }
      .xsc-open-btn:hover { background: color-mix(in srgb, currentColor 7%, transparent); }
      .xsc-sel-btn {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        padding: 6px 11px;
        border-radius: 8px;
        border: 1px solid color-mix(in srgb, currentColor 18%, transparent);
        background: var(--dsw-alias-button-floating-fill, Canvas);
        color: var(--dsw-alias-label-primary, CanvasText);
        font-size: 12px;
        font-weight: 500;
        cursor: pointer;
        box-shadow: 0 4px 14px rgba(0, 0, 0, 0.14);
      }
      .xsc-sel-btn:hover, .xsc-sel-btn:focus-visible { background: var(--dsw-alias-button-floating-hover, ButtonFace); }
      .xsc-selection-actions { display: flex; flex-wrap: wrap; gap: 4px; }
      .xsc-root {
        display: flex;
        flex-direction: column;
        height: 100%;
        min-height: 0;
        color: inherit;
        font-size: 13px;
        line-height: 1.5;
        position: relative;
      }
      .xsc-header {
        display: flex;
        align-items: center;
        gap: 6px;
        padding: 8px 12px;
        border-bottom: 1px solid color-mix(in srgb, currentColor 12%, transparent);
        flex-shrink: 0;
      }
      .xsc-badge {
        margin-inline-end: auto;
        font-size: 11px;
        font-weight: 600;
        padding: 2px 7px;
        border-radius: 999px;
        background: color-mix(in srgb, currentColor 9%, transparent);
        white-space: nowrap;
      }
      .xsc-parent-status {
        padding: 4px 12px;
        color: var(--dsw-text-secondary, inherit);
        font-size: 12px;
      }
      .xsc-model-wrap {
        margin-inline-start: auto;
        min-width: 0;
      }
      .xsc-model-trigger {
        display: flex;
        align-items: center;
        max-width: 100%;
        gap: 4px;
        height: 28px;
        padding: 0 4px 0 8px;
        border: none;
        border-radius: var(--dsw-radius-sm);
        background: transparent;
        color: var(--dsw-alias-label-secondary);
        font: 400 13px/20px var(--dsw-font-family);
        cursor: pointer;
      }
      .xsc-model-trigger:hover:not(:disabled) { background: var(--dsw-alias-interactive-bg-hover); }
      .xsc-model-trigger:focus-visible {
        outline: 2px solid var(--dsw-focus-ring-color, var(--dsw-alias-state-business-primary));
      }
      .xsc-model-trigger:disabled { color: var(--dsw-alias-label-dimmed); cursor: default; }
      .xsc-model-label, .xsc-model-effort, .xsc-model-menu-value {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }
      .xsc-model-effort { color: var(--dsw-alias-label-caption); flex-shrink: 1000; }
      .xsc-model-trigger svg, .xsc-model-menu-line svg {
        flex-shrink: 0;
        color: var(--dsw-alias-label-caption);
      }
      .xsc-model-trigger[aria-expanded="true"] svg { transform: rotate(180deg); }
      div.xsc-model-menu[data-anchor-side="top"] {
        min-width: min(240px, calc(100vw - 24px));
        max-width: min(420px, calc(100vw - 24px));
        max-height: min(360px, calc(100dvh - 96px));
      }
      .xsc-model-menu-line {
        display: flex;
        align-items: center;
        gap: 8px;
      }
      .xsc-model-menu-value {
        margin-inline-start: auto;
        color: var(--dsw-alias-label-caption);
      }
      .xsc-icon-btn {
        padding: 4px 8px;
        border-radius: 7px;
        border: 1px solid color-mix(in srgb, currentColor 14%, transparent);
        background: transparent;
        color: inherit;
        font-size: 12px;
        cursor: pointer;
        white-space: nowrap;
      }
      .xsc-icon-btn:hover:not(:disabled) { background: color-mix(in srgb, currentColor 7%, transparent); }
      .xsc-icon-btn:disabled { opacity: 0.5; cursor: not-allowed; }
      .xsc-menu-wrap { position: relative; }
      .xsc-menu {
        position: absolute;
        right: 0;
        top: calc(100% + 4px);
        z-index: 30;
        min-width: 128px;
        padding: 4px;
        border-radius: 8px;
        border: 1px solid color-mix(in srgb, currentColor 18%, transparent);
        background: var(--dsw-bg-elevated, var(--dsw-bg-primary, Canvas));
        box-shadow: 0 8px 24px rgba(0, 0, 0, 0.18);
      }
      .xsc-menu-item {
        width: 100%;
        text-align: left;
        padding: 6px 8px;
        border: none;
        border-radius: 6px;
        background: transparent;
        color: inherit;
        font-size: 12px;
        cursor: pointer;
      }
      .xsc-menu-item:hover:not(:disabled) { background: color-mix(in srgb, currentColor 9%, transparent); }
      .xsc-menu-item:disabled { opacity: 0.45; cursor: not-allowed; }
      .xsc-body {
        flex: 1;
        min-height: 0;
        overflow-y: auto;
        padding: 16px 16px 18px;
        display: flex;
        flex-direction: column;
        gap: 16px;
      }
      .xsc-body-native { overflow: hidden; padding: 0; }
      .xsc-body-native > :is(.xsc-banner, .xsc-error, .xsc-modal-box) { margin: 0 16px; }
      .xsc-body-native > :first-child:is(.xsc-banner, .xsc-error, .xsc-modal-box) { margin-top: 16px; }
      [data-xsc-native-transcript] { flex: 1; display: flex; flex-direction: column; min-height: 0; }
      [data-xsc-native-transcript] [data-composer-card],
      [data-xsc-native-transcript] [data-chat-flow-kind="context"],
      [data-xsc-native-transcript] [data-chat-flow-kind="request-prompt"] { display: none; }
      .xsc-empty {
        opacity: 0.72;
        font-size: 12px;
        padding: 12px 4px;
      }
      .xsc-user {
        align-self: flex-end;
        max-width: min(90%, 42em);
        white-space: pre-wrap;
        overflow-wrap: anywhere;
      }
      .xsc-reply { min-width: 0; overflow-wrap: anywhere; }
      .xsc-reply > * + * { margin-top: 8px; }
      .xsc-disclosure, .xsc-turn-status, .xsc-reply-meta {
        color: var(--dsw-text-secondary, inherit);
        font-size: 12px;
      }
      .xsc-disclosure summary { cursor: pointer; }
      .xsc-disclosure > div { margin: 6px 0 0 10px; }
      .xsc-reply-meta { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
      .xsc-copy {
        background: transparent;
        color: inherit;
        border: none;
        border-radius: 5px;
        padding: 2px 5px;
        font: inherit;
        cursor: pointer;
      }
      .xsc-copy:hover { background: color-mix(in srgb, currentColor 10%, transparent); }
      .xsc-banner {
        padding: 8px 10px;
        border-radius: 8px;
        font-size: 12px;
        border: 1px solid color-mix(in srgb, currentColor 16%, transparent);
        background: color-mix(in srgb, currentColor 5%, transparent);
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
      }
      .xsc-error {
        padding: 8px 10px;
        border-radius: 8px;
        font-size: 12px;
        border: 1px solid rgba(220, 38, 38, 0.45);
        background: rgba(220, 38, 38, 0.08);
        display: flex;
        align-items: flex-start;
        justify-content: space-between;
        gap: 8px;
      }
      .xsc-quotes {
        display: flex;
        flex-direction: column;
        gap: 6px;
        padding: 0 12px 6px;
        max-height: min(160px, 24dvh);
        overflow-y: auto;
        overscroll-behavior: contain;
      }
      .xsc-quote-card {
        flex: none;
        border: 1px solid color-mix(in srgb, currentColor 14%, transparent);
        border-radius: 8px;
        padding: 6px 8px;
        font-size: 12px;
        background: color-mix(in srgb, currentColor 4%, transparent);
      }
      .xsc-quote-head { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
      .xsc-quote-body { margin-top: 5px; white-space: pre-wrap; word-break: break-word; max-height: 120px; overflow-y: auto; opacity: 0.88; }
      .xsc-sent-quotes { display: block; margin-block-end: 4px; min-width: 0; text-align: start; }
      .xsc-sent-quotes [aria-expanded="true"] svg { transform: rotate(180deg); }
      .xsc-sent-quote-body {
        display: block;
        max-height: min(160px, 24dvh);
        overflow: auto;
        overscroll-behavior: contain;
        overflow-wrap: anywhere;
        white-space: pre-wrap;
        margin-block: 4px 8px;
        padding-inline-start: 8px;
        border-inline-start: 2px solid var(--dsw-alias-border-l2);
        color: var(--dsw-alias-label-secondary);
      }
      .xsc-footer {
        padding: 8px 8px 30px;
        display: flex;
        flex-direction: column;
        gap: 6px;
        flex-shrink: 0;
      }
      [data-xsc-native-transcript] .xsc-footer { padding-bottom: 0; }
      .xsc-composer {
        box-sizing: border-box;
        width: 100%;
        max-width: 912px;
        margin-inline: auto;
        padding-top: 8px;
        position: relative;
        display: flex;
        flex-direction: column;
        gap: 12px;
        --dsw-elevation-stroke-color: var(--dsw-alias-border-l2);
        border-radius: var(--dsw-radius-panel);
        background: var(--dsw-specific-input-major);
        box-shadow: var(--dsw-elevation-soft);
        font-size: var(--dsh-content-font-size, 14px);
        line-height: calc(24px + var(--dsh-content-font-delta, 0px));
      }
      .xsc-textarea {
        width: 100%;
        box-sizing: border-box;
        display: block;
        field-sizing: content;
        min-height: 36px;
        max-height: min(336px, 32vh);
        resize: none;
        padding: 4px 8px 0 14px;
        border: 0;
        background: transparent;
        color: var(--dsw-alias-label-primary);
        caret-color: var(--dsw-alias-state-business-primary);
        font: inherit;
        outline: none;
      }
      .xsc-actions { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
      .xsc-textarea::placeholder { color: var(--dsw-alias-label-caption); }
      .xsc-composer-actions { display: flex; align-items: center; gap: 8px; padding: 4px 8px 8px; }
      @media (max-width: 440px) {
        .xsc-composer-actions { gap: 4px; }
      }
      .xsc-send {
        corner-shape: round;
        flex: none;
        width: 32px;
        height: 32px;
        display: grid;
        place-items: center;
        padding: 0;
        border-radius: 999px;
        border: none;
        background: var(--dsw-alias-button-info-fill);
        color: var(--dsw-alias-label-on-color);
        cursor: pointer;
      }
      .xsc-send:hover:not(:disabled) { background: var(--dsw-alias-button-info-hover); }
      .xsc-send:disabled { opacity: 0.4; cursor: default; }
      .xsc-send[aria-busy="true"] { opacity: 1; cursor: progress; }
      .xsc-primary-btn {
        padding: 5px 12px;
        border-radius: 7px;
        border: none;
        background: var(--dsw-accent, #2563eb);
        color: #ffffff;
        font-size: 12px;
        font-weight: 500;
        cursor: pointer;
      }
      .xsc-primary-btn:disabled { opacity: 0.45; cursor: not-allowed; }
      .xsc-modal-box {
        padding: 10px;
        border-radius: 8px;
        border: 1px solid color-mix(in srgb, currentColor 18%, transparent);
        background: color-mix(in srgb, currentColor 4%, transparent);
        display: flex;
        flex-direction: column;
        gap: 8px;
        font-size: 12px;
      }
      .xsc-input {
        width: 100%;
        box-sizing: border-box;
        padding: 5px 8px;
        border-radius: 6px;
        border: 1px solid color-mix(in srgb, currentColor 18%, transparent);
        background: transparent;
        color: inherit;
        font: inherit;
      }
    `;

    function ensureStyles() {
      const doc = globalThis.document;
      if (!doc || !doc.head) return;
      let style = doc.getElementById(STYLE_ID);
      if (!style) {
        style = doc.createElement('style');
        style.id = STYLE_ID;
        doc.head.appendChild(style);
      }
      style.textContent = CSS_TEXT;
    }

    function utf8Bytes(text) {
      if (typeof TextEncoder !== 'undefined') {
        return new TextEncoder().encode(String(text ?? '')).length;
      }
      return unescape(encodeURIComponent(String(text ?? ''))).length;
    }

    function extractTitle(text) {
      const firstLine = String(text ?? '')
        .split(/\r?\n/u)
        .map((line) => line.replace(/\s+/gu, ' ').trim())
        .find((line) => line.length > 0) ?? '';
      return Array.from(firstLine).slice(0, 30).join('') || '临时侧聊';
    }

    function extractPromoteTitle(text) {
      const raw = String(text ?? '');
      const withoutQuotes = raw
        .replace(/^(?:\[引用材料(?: \d+)?\]\r?\n[\s\S]*?\r?\n\[\/引用材料\]\s*)+/gu, '')
        .trim();
      if (withoutQuotes) {
        return extractTitle(withoutQuotes);
      }
      const innerMatch = /\[引用材料(?: \d+)?\]\r?\n([\s\S]*?)\r?\n\[\/引用材料\]/u.exec(raw);
      if (innerMatch?.[1]?.trim()) {
        return extractTitle(innerMatch[1]);
      }
      return '正式会话';
    }

    function validateQuoteAddition(existingQuotes, rawText) {
      if (typeof rawText !== 'string' || rawText.trim() === '') {
        return { ok: false, error: '选区内容为空，未添加引用。' };
      }
      if (existingQuotes.length >= MAX_QUOTE_COUNT) {
        return {
          ok: false,
          error: `未发送引用已达 ${MAX_QUOTE_COUNT} 条上限，请先移除部分引用。`,
        };
      }
      const bytes = utf8Bytes(rawText);
      if (bytes > MAX_QUOTE_BYTES) {
        return {
          ok: false,
          error: `单段引用超过上限（${bytes} > ${MAX_QUOTE_BYTES} 字节 UTF-8），请缩短选区后重试。`,
        };
      }
      const existingBytes = existingQuotes.reduce((sum, item) => sum + utf8Bytes(item.text), 0);
      if (existingBytes + bytes > MAX_TOTAL_QUOTES_BYTES) {
        return {
          ok: false,
          error: `未发送引用总计超过上限（${existingBytes + bytes} > ${MAX_TOTAL_QUOTES_BYTES} 字节 UTF-8），请先移除部分引用或缩短内容。`,
        };
      }
      return { ok: true, bytes };
    }

    function composePromptText(quotes, draftText) {
      const trimmedDraft = String(draftText ?? '').trim();
      if (!Array.isArray(quotes) || quotes.length === 0) return trimmedDraft;
      const blocks = quotes.map((quote, index) => `[引用材料 ${index + 1}]\n${quote.text}\n[/引用材料]`);
      return trimmedDraft ? `${blocks.join('\n\n')}\n\n${trimmedDraft}` : blocks.join('\n\n');
    }

    function readSentQuotes(text) {
      const prefix = /\[引用材料(?: \d+)?\]\r?\n([\s\S]*?)\r?\n\[\/引用材料\](?:\r?\n\r?\n|$)/uy;
      const quotes = [];
      let end = 0;
      for (let match; quotes.length < MAX_QUOTE_COUNT && (match = prefix.exec(text));) {
        quotes.push(match[1]);
        end = prefix.lastIndex;
      }
      return { quotes, end };
    }

    function matchSentQuotes(text, from) {
      if (from !== 0) return undefined;
      const { quotes, end } = readSentQuotes(text);
      if (end) return { id: SENT_QUOTES_NODE, start: 0, end, data: { quotes } };
    }

    function SentQuotes({ quotes, interactive = true }) {
      const [open, setOpen] = React.useState(false);
      const previewId = React.useId();
      const label = `引用上下文 · ${quotes.length} 段`;
      return e('span', { className: 'xsc-sent-quotes' },
        interactive ? e(Button, {
          type: 'button', size: 'sm', 'aria-expanded': open,
          'aria-controls': open ? previewId : undefined, onClick: () => setOpen((value) => !value),
        }, label, e(IconChevronDownOutlineRegular, { size: 12 })) : label,
        open && interactive ? e('span', {
          id: previewId, className: 'xsc-sent-quote-body', role: 'region', 'aria-label': label, tabIndex: 0,
        }, quotes.join('\n\n')) : null,
      );
    }

    function NativeSentQuotes({ node, raw, interactive }) {
      return React.useContext(SideTranscript)
        ? e(SentQuotes, { quotes: node.data.quotes, interactive })
        : e(UserTextRun, { text: raw });
    }

    function isKnownPromoteFailure(code) {
      return typeof code === 'string' && KNOWN_PROMOTE_FAILURES.has(code);
    }

    function sameRoute(a, b) {
      return Boolean(a && b && a.provider === b.provider && a.model === b.model);
    }

    function catalogModel(catalog, selection) {
      if (!selection) return undefined;
      const group = catalog?.groups?.find((g) => g.id === selection.provider);
      return group?.models?.find((m) => m.id === selection.model);
    }

    function supportsEffort(model, effort) {
      return effort === undefined || model?.reasoning?.efforts?.some((level) => level.id === effort) === true;
    }

    function effortLabel(reasoning, effort) {
      if (!reasoning?.efforts?.length) return effort === undefined ? '' : '思考强度不可用';
      const level = reasoning.efforts.find((item) => item.id === (effort ?? reasoning.defaultEffort));
      if (effort !== undefined) return level?.name ?? '思考强度不可用';
      return level ? `默认（${level.name}）` : '提供方默认';
    }

    function modelMenuLine(label, value) {
      return e('span', { className: 'xsc-model-menu-line' },
        label, e('span', { className: 'xsc-model-menu-value' }, value), e(IconChevronRightOutlineRegular, { size: 12 }),
      );
    }

    function assistantText(blocks, kind) {
      return (blocks ?? [])
        .filter((block) => (block?.kind ?? block?.type) === kind && typeof block.text === 'string')
        .map((block) => block.text)
        .join('\n');
    }

    function AssistantReply({ message: { text, reasoning } }) {
      const { copied, onCopy } = useClipboardCopy(text);
      return e('article', { className: 'xsc-reply', 'aria-label': '模型回复' },
        reasoning ? e('details', { className: 'xsc-disclosure' },
          e('summary', null, '思考过程'),
          e(MarkdownText, { text: reasoning, labels: MARKDOWN_LABELS, variant: 'compact' }),
        ) : null,
        text.trim() ? e(MarkdownText, { text, labels: MARKDOWN_LABELS }) : null,
        text.trim() ? e('div', { className: 'xsc-reply-meta' },
          e('button', { type: 'button', className: 'xsc-copy', onClick: onCopy }, copied ? '已复制' : '复制回复'),
        ) : null,
      );
    }

    function FixedChatView({ renderSlot }) {
      return renderSlot('conversation.session', { view: 'chat' });
    }

    function NativeTranscript({ renderFactorySlot, t }) {
      // The Side Chat composer and promotion flow own sending and branching for this session.
      const branch = globalThis.CSS.escape(t('message.branch'));
      return e(SideTranscript.Provider, { value: true },
        e('div', { 'data-xsc-native-transcript': '' },
          e('style', null, `[data-xsc-native-transcript] [data-clock] button[aria-label="${branch}"] { display: none; }`),
          renderFactorySlot('conversation.content', {
            variant: 'embedded', phase: 'active', hero: false,
            onWorkspaceSelected: async () => {},
          }, { slots: { views: FixedChatView } }),
        ),
      );
    }

    function parseEventsToMessages(records, baseline) {
      const list = Array.isArray(records) ? records.map((entry) => entry?.event ?? entry) : [];
      const out = baseline ? [...baseline.messages] : [];
      let lastHeaderModel = baseline?.lastHeaderModel ?? null;
      let selectedModel = baseline?.selectedModel ?? null;
      for (const ev of list) {
        if (!ev || typeof ev !== 'object') continue;
        if (ev.type === 'model/selection') {
          const { provider, model, reasoningEffort } = ev.data ?? {};
          if (provider && model) {
            selectedModel = reasoningEffort ? { provider, model, reasoningEffort } : { provider, model };
          }
          continue;
        }
        if (ev.type === 'request/header') {
          const header = ev.data?.header;
          const cfg = header?.config ?? ev.data?.config;
          if (cfg?.provider && cfg?.model) {
            lastHeaderModel = cfg.reasoningEffort
              ? { provider: cfg.provider, model: cfg.model, reasoningEffort: cfg.reasoningEffort }
              : { provider: cfg.provider, model: cfg.model };
            selectedModel = header?.adapterDefaults?.reasoningEffort
              ? { provider: cfg.provider, model: cfg.model }
              : lastHeaderModel;
          }
          continue;
        }
        if (ev.type === 'user/message') {
          if (ev.data?.source?.kind !== 'user' || ev.surfaceOp === 'replace' || ev.surfaceOp?.op === 'replace') continue;
          const text = (ev.data?.content ?? [])
            .filter((part) => part?.type === 'text' && typeof part.text === 'string')
            .map((part) => part.text)
            .join('\n');
          if (text) {
            const requestId = ev.data.source.rpcId;
            out.push({ id: ev.data?.id ?? `u-${ev.seq}`, role: 'user', text, ...(requestId ? { requestId } : {}) });
          }
          continue;
        }
        if (ev.type === 'assistant/message') {
          if (ev.surfaceOp === 'replace' || ev.surfaceOp?.op === 'replace') continue;
          // DSH 的真实事件把模型消息包在 data.message，不是压平的测试载荷。
          const message = ev.data?.message ?? ev.data;
          const text = assistantText(message?.content, 'text');
          const reasoning = assistantText(message?.content, 'reasoning');
          const { provider, model } = message?.source ?? message ?? {};
          if (text || reasoning) {
            out.push({
              id: message?.id ?? `a-${ev.seq}`,
              role: 'assistant',
              text,
              ...(reasoning ? { reasoning } : {}),
              ...(Number.isInteger(ev.data?.turn) && Number.isInteger(ev.data?.step)
                ? { turn: ev.data.turn, step: ev.data.step } : {}),
              model: provider && model ? { provider, model } : lastHeaderModel,
            });
          }
          continue;
        }
        if (ev.type === 'turn/end') {
          const reason = ev.data?.reason;
          if (reason?.kind === 'error') {
            const text = reason.error?.code === 'AUTH' ? '模型鉴权失败' : reason.error?.message ?? reason.error?.code ?? '模型请求失败';
            out.push({ id: `error-${ev.seq}`, role: 'notice', text: String(text) });
          } else if (reason?.kind === 'aborted') {
            out.push({ id: `stop-${ev.seq}`, role: 'notice', text: '本轮已停止。' });
          }
        }
      }
      return { messages: out, lastHeaderModel, selectedModel };
    }

    function nextId() {
      if (globalThis.crypto && typeof globalThis.crypto.randomUUID === 'function') {
        return globalThis.crypto.randomUUID();
      }
      return `${Date.now()}-${Math.random().toString(16).slice(2)}`;
    }

    function threadIdForTab(tab) {
      const address = tab?.contentId ?? '';
      const prefix = [TAB_PAGE_PREFIX, TAB_RESOURCE_PREFIX].find((value) => address.startsWith(value));
      const id = prefix && address.slice(prefix.length);
      return id && THREAD_ID.test(id) ? id : undefined;
    }

    function stateKeyFor(parentId, threadId) {
      return parentId && (threadId ? JSON.stringify([parentId, threadId]) : parentId);
    }

    function createRpcClient(customFetch) {
      const doFetch = customFetch ?? globalThis.fetch?.bind(globalThis);
      const post = async (urlPath, method, payload) => {
        if (typeof doFetch !== 'function') throw new Error('fetch 不可用');
        const rpcId = nextId();
        const res = await doFetch(urlPath, {
          method: 'POST',
          credentials: 'same-origin',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ type: 'client-request', rpcId, method, payload }),
        });
        if (res.status === 404 && method === 'models/catalog') {
          return post('/api/session/modelCatalog', 'session/modelCatalog', payload);
        }
        if (!res.ok) {
          throw new Error(`请求失败（HTTP ${res.status}）`);
        }
        const env = await res.json();
        if (env?.type !== 'server-response' || env?.rpcId !== rpcId) {
          throw new Error('响应信封不匹配');
        }
        if (env.result?.ok !== true) {
          const err = new Error(String(env.result?.error?.message ?? env.result?.error?.code ?? '请求失败'));
          err.code = env.result?.error?.code;
          err.details = env.result?.error?.details;
          throw err;
        }
        return env.result.value;
      };
      return {
        remote: (method, args) => post(`/api/${method}`, method, { args }),
        sideChat: (method, payload = {}) => post(ROUTE_PATH, method, payload),
      };
    }

    function resolveRpcClient(options = {}) {
      // DSH 把插件配置（含 RPC 传输配置）传给 apply 的第二个参数，不是测试替身。
      const rpc = options?.rpc;
      if (typeof rpc?.sideChat === 'function' && typeof rpc?.remote === 'function') return rpc;
      return createRpcClient(typeof options?.fetch === 'function' ? options.fetch : undefined);
    }

    function mergePendingLocalMessages(prevMessages, parsedMessages, running) {
      if (!running) return parsedMessages;
      const admitted = new Set(parsedMessages.map((message) => message.requestId));
      const pending = prevMessages.filter((message) =>
        message.requestId && message.id === `local-${message.requestId}` && !admitted.has(message.requestId),
      );
      return pending.length ? [...parsedMessages, ...pending] : parsedMessages;
    }

    async function readSideExecution(rpc, sessionId, previous, deferHistoryWhileRunning = false) {
      // 先取会话状态，再按同一个日志截点读取事件：不能拿较旧的事件页搭配
      // 较新的「已空闲」状态，否则轮询可能在看到最终回复前就停止。
      const state = await rpc.remote('session/state', { request: { sessionId } });
      let cursor = state?.cursor;
      const running = state?.running === true || Boolean(state?.queue?.length);
      const baseline = previous?.sessionId === sessionId && Number.isSafeInteger(previous.cursor)
        && Number.isSafeInteger(cursor) && previous.cursor <= cursor ? previous : null;
      if (baseline && baseline.cursor === cursor) return { ...baseline, running };
      // The native transcript already follows the live stream. Leave the history cursor
      // at the last read cut so the next idle read can catch up in one pass.
      if (deferHistoryWhileRunning && running && baseline) return { ...baseline, running };

      const eventSeq = (record) => (record?.event ?? record)?.seq;
      const pages = [];
      let beforeSeq;
      for (;;) {
        const page = await rpc.remote('session/events', {
          request: {
            address: { kind: 'session', sessionId },
            ...(cursor === undefined ? {} : { throughSeq: cursor }),
            ...(beforeSeq === undefined ? {} : { beforeSeq }),
          },
        });
        if (!Array.isArray(page?.records) && (cursor !== undefined || beforeSeq !== undefined)) {
          throw new Error('读取侧聊历史时未收到事件页');
        }
        cursor ??= page?.cursor;
        const records = Array.isArray(page?.records) ? page.records : [];
        pages.push(baseline ? records.filter((record) => eventSeq(record) > baseline.cursor) : records);
        if (!page?.hasMore) break;
        const firstSeq = eventSeq(records[0]);
        if (baseline && firstSeq <= baseline.cursor + 1) break;
        if (!Number.isSafeInteger(firstSeq) || firstSeq <= 0 || (beforeSeq !== undefined && firstSeq >= beforeSeq)) {
          throw new Error('读取侧聊历史时分页游标未前进');
        }
        beforeSeq = firstSeq;
      }
      return { ...parseEventsToMessages(pages.reverse().flat(), baseline), sessionId, cursor, running };
    }

    function createStateStore() {
      const states = new Map();
      const listeners = new Set();

      const emptyState = () => ({
        sideSessionId: null,
        title: '',
        status: 'empty',
        quotes: [],
        draft: '',
        pendingRequest: null,
        selectedModel: null,
        modelInvalid: false,
        messages: [],
        running: false,
        error: '',
        saveWarning: '',
        hydrateError: '',
        contextStatus: '',
        parentContext: undefined,
        parentContextUsed: null,
        promotedFormalId: null,
        promotedTitle: '',
        hasRenamed: false,
        hydrated: false,
      });

      const get = (parentId) => {
        if (!parentId) return emptyState();
        let entry = states.get(parentId);
        if (!entry) {
          entry = emptyState();
          states.set(parentId, entry);
        }
        return entry;
      };

      const update = (parentId, updater) => {
        if (!parentId) return emptyState();
        const prev = get(parentId);
        const next = typeof updater === 'function' ? updater(prev) : { ...prev, ...updater };
        if (next === prev) return prev;
        states.set(parentId, next);
        for (const fn of listeners) fn(parentId, next);
        return next;
      };

      const subscribe = (fn) => {
        listeners.add(fn);
        return () => listeners.delete(fn);
      };

      const isSideSession = (sessionId) => {
        if (!sessionId) return false;
        for (const state of states.values()) {
          if (state.sideSessionId === sessionId) return true;
        }
        return false;
      };

      return { get, update, subscribe, emptyState, isSideSession };
    }

    function apply(ctx, options = {}) {
      ensureStyles();
      const rpc = resolveRpcClient(options);
      const store = createStateStore();
      const catalogCache = { value: null };
      const draftTimers = new Map();

      const persistThreadState = async (parentSessionId, threadId, patch, { throwOnError = false } = {}) => {
        if (!parentSessionId) return;
        const key = stateKeyFor(parentSessionId, threadId);
        try {
          await rpc.sideChat('saveDraft', { parentSessionId, threadId, ...patch });
          store.update(key, (prev) => (prev.saveWarning ? { ...prev, saveWarning: '' } : prev));
        } catch (error) {
          const msg = `保存侧聊草稿失败（刷新后可能丢失）：${String(error?.message ?? error)}`;
          store.update(key, (prev) => ({ ...prev, saveWarning: msg }));
          if (throwOnError) throw error;
        }
      };

      const scheduleDraftPersist = (parentId, threadId, draftText) => {
        if (!parentId) return;
        const key = stateKeyFor(parentId, threadId);
        cancelScheduledDraft(key);
        const save = () => {
          draftTimers.delete(key);
          void persistThreadState(parentId, threadId, { draft: draftText });
        };
        draftTimers.set(key, { timer: globalThis.setTimeout(save, 300), save });
      };

      const cancelScheduledDraft = (key, flush = false) => {
        const pending = draftTimers.get(key);
        if (pending) {
          globalThis.clearTimeout(pending.timer);
          draftTimers.delete(key);
          if (flush) pending.save();
        }
      };

      const useThreadState = (key) => {
        const [, setTick] = React.useState(0);
        React.useEffect(() => {
          return store.subscribe((changedId) => {
            if (changedId === key) setTick((n) => n + 1);
          });
        }, [key]);
        return store.get(key);
      };

      const hasPendingOrActive = (s) =>
        Boolean(s.sideSessionId && s.status !== 'formal') ||
        Boolean(s.parentContext) ||
        s.quotes.length > 0 ||
        s.draft.trim() !== '';

      function OpenSideChatButton(props) {
        const sessionId = props?.sessionId;
        if (!sessionId) return null;
        return e(
          'button',
          {
            type: 'button',
            className: 'xsc-open-btn',
            title: '在右侧新建临时侧聊',
            onClick: () => openNewSideTab(sessionId),
          },
          '侧边提问',
        );
      }

      function openSavedThread(parentId, threadId) {
        const existing = ctx.sidebarRight.tabsIn?.(parentId)?.find(
          (tab) => tab.kind === TAB_KIND && threadIdForTab(tab) === threadId,
        );
        if (existing) {
          if (ctx.sidebarRight.isExpanded?.() === false) ctx.sidebarRight.toggleExpanded();
          ctx.sidebarRight.focus(existing.id);
          return;
        }
        ctx.sidebarRight.openResource(`${TAB_RESOURCE_PREFIX}${threadId ?? 'legacy'}`, { kind: TAB_KIND });
      }

      function currentSideTab(parentId) {
        const tab = ctx.sidebarRight?.active?.();
        return isActiveThread(parentId, tab) ? tab : null;
      }

      function isActiveThread(parentId, tab) {
        if (tab?.kind !== TAB_KIND) return false;
        const state = store.get(stateKeyFor(parentId, threadIdForTab(tab)));
        return state.status !== 'closed' && state.status !== 'formal';
      }

      function isCurrentParent(parentId) {
        return Boolean(parentId && ctx.sidebarRight?.mounted?.getSnapshot() === parentId && !store.isSideSession(parentId));
      }

      const sessionInput = (scope) => scope?.get?.('conversation')?.input.for(scope);

      function openNewSideTab(parentId) {
        if (!isCurrentParent(parentId)) return null;
        ctx.sidebarRight.openTab(TAB_KIND);
        return currentSideTab(parentId);
      }

      async function openSideEntry(parentId) {
        if (!isCurrentParent(parentId)) return false;
        const open = currentSideTab(parentId)
          ?? ctx.sidebarRight.tabsIn?.(parentId)?.findLast((tab) => isActiveThread(parentId, tab));
        if (open) {
          openSavedThread(parentId, threadIdForTab(open));
          return true;
        }
        const saved = await rpc.sideChat('listForParent', { parentSessionId: parentId }).catch(() => null);
        if (!isCurrentParent(parentId)) return false;
        const nowOpen = currentSideTab(parentId);
        if (nowOpen || saved?.threads?.length) {
          openSavedThread(parentId, nowOpen ? threadIdForTab(nowOpen) : saved.threads[0].threadId ?? undefined);
          return true;
        }
        return Boolean(openNewSideTab(parentId));
      }

      const sideClaim = (parentId) => ({
        claim: {
          name: 'side',
          token: '/side ',
          hint: '可输入问题，也可直接打开侧聊',
          async submit(args, scope) {
            if (sessionInput(scope)?.state.getSnapshot()?.attachmentIds?.length) {
              return { kind: 'error', text: SIDE_TEXT_ONLY };
            }
            const draft = args.trim();
            if (!draft) {
              return await openSideEntry(parentId) ? { kind: 'success' } : { kind: 'error', text: '当前主会话已切换，保留原草稿。' };
            }
            if (utf8Bytes(draft) > MAX_DRAFT_BYTES) {
              return { kind: 'error', text: `侧聊草稿超过 ${MAX_DRAFT_BYTES} 字节 UTF-8 上限。` };
            }
            const tab = openNewSideTab(parentId);
            if (!tab) return { kind: 'error', text: '当前主会话已切换，保留原草稿。' };
            const threadId = threadIdForTab(tab);
            store.update(stateKeyFor(parentId, threadId), (prev) => ({ ...prev, status: 'draft', draft }));
            void persistThreadState(parentId, threadId, { draft });
            return { kind: 'success' };
          },
        },
      });

      function addSelectedQuote(props, useCurrent) {
        const parentId = props.sessionId;
        const text = props.readText?.();
        if (!isCurrentParent(parentId) || typeof text !== 'string') {
          props.dismiss?.();
          return;
        }
        const tab = (useCurrent ? currentSideTab(parentId) : null) ?? openNewSideTab(parentId);
        if (!tab) return;
        const threadId = threadIdForTab(tab);
        const key = stateKeyFor(parentId, threadId);
        const check = validateQuoteAddition(store.get(key).quotes, text);
        if (!check.ok) {
          store.update(key, (prev) => ({ ...prev, error: check.error }));
        } else {
          const quote = { id: nextId(), text, bytes: check.bytes, expanded: false };
          const updated = store.update(key, (prev) => ({
            ...prev,
            status: prev.sideSessionId ? prev.status : 'draft',
            quotes: [...prev.quotes, quote],
            parentContext: null,
            contextStatus: '',
            error: '',
          }));
          void persistThreadState(parentId, threadId, { quotes: updated.quotes, dropParentContext: true });
        }
        props.clearSelection?.();
        props.dismiss?.();
        if (useCurrent) openSavedThread(parentId, threadId);
      }

      function SelectionAction(props) {
        const enabled = props.useSession?.((session) => !session?.removed
          && (!session?.subagent || session.subagent.address.mode === 'continuable')) ?? true;
        const sideEnabled = isCurrentParent(props.sessionId);
        React.useEffect(() => {
          if (!enabled) props.dismiss?.();
        }, [enabled, props.dismiss]);
        if (!enabled) return null;
        const keepSelection = (event) => event.preventDefault();
        return e('div', { className: 'xsc-selection-actions' },
          props.inputActions ? e('button', {
            type: 'button', className: 'xsc-sel-btn', onPointerDown: keepSelection,
            onClick: () => {
              const text = props.readText?.();
              if (text && !props.inputActions.insertQuote(text)) return;
              props.clearSelection?.();
              props.dismiss?.();
            },
          }, props.t?.('quote.add') ?? '引用文本') : null,
          sideEnabled
            ? e('button', { type: 'button', className: 'xsc-sel-btn', onPointerDown: keepSelection, onClick: () => addSelectedQuote(props, false) }, '在新侧聊中提问')
            : null,
          sideEnabled && currentSideTab(props.sessionId)
            ? e('button', { type: 'button', className: 'xsc-sel-btn', onPointerDown: keepSelection, onClick: () => addSelectedQuote(props, true) }, '引用到当前侧聊')
            : null,
        );
      }

      function SideChatTabTitle({ sessionId, useTabInfo }) {
        const tab = useTabInfo().tab;
        return useThreadState(stateKeyFor(sessionId, threadIdForTab(tab))).title || tab.title || '临时侧聊';
      }

      const permissionSlot = 'conversation.input.permission';
      function NativePermissionControl({ locked, sessionId, useProjection, useSession, onAccessReady }) {
        // The native InputBar owns this slot, so the side composer reuses its registered control and catalog.
        const entry = React.useSyncExternalStore(
          (listener) => ctx.slots.subscribe(permissionSlot, listener),
          () => ctx.slots.entriesOfSlot(permissionSlot)[0],
        );
        if (entry?.options?.id === GEMINI_PROVIDER) {
          return e(entry.component, { locked, sessionId, useProjection, useSession, onAccessReady, sideComposer: true });
        }
        const native = entry?.inject?.(sessionId);
        if (!native?.hooks?.permissionCatalog || !native.select) return null;
        const catalog = native.hooks.permissionCatalog;
        return e(entry.component, {
          locked,
          select: native.select,
          useProjection,
          t: ctx.locale.bind(entry.locale),
          usePermissionCatalog: (select) => React.useSyncExternalStore(catalog.subscribe, () => select(catalog.getSnapshot())),
        });
      }

      function NativeComposerDock({ sessionId, useProjection, useSession }) {
        const composer = React.useContext(SideComposer);
        return composer?.((locked, onAccessReady) => e(NativePermissionControl, {
          locked, sessionId, useProjection, useSession, onAccessReady,
        })) ?? null;
      }

      function SideChatTabBody(props) {
        const parentId = props?.sessionId;
        const parentRunning = props.useSession?.((session) => session?.running === true);
        const tabInfo = typeof props?.useTabInfo === 'function'
          ? props.useTabInfo()
          : typeof props?.hooks?.tabInfo === 'function'
            ? props.hooks.tabInfo()
            : null;
        const threadId = threadIdForTab(tabInfo?.tab);
        const stateKey = stateKeyFor(parentId, threadId);
        const s = useThreadState(stateKey);
        const gemini = s.selectedModel?.provider === GEMINI_PROVIDER;
        const blockStore = (gemini && s.sideSessionId
          ? ctx.get?.('conversation')?.blocks?.storeFor(s.sideSessionId) : null) ?? NO_COMPOSER_BLOCK;
        const blocked = React.useSyncExternalStore(blockStore.subscribe, blockStore.getSnapshot);
        const onAccessReady = React.useCallback(() => {
          store.update(stateKey, (previous) => previous.accessError
            ? { ...previous, error: previous.error === previous.accessError ? '' : previous.error, accessError: '' }
            : previous);
        }, [stateKey]);
        const persistState = (patch, options) => persistThreadState(parentId, threadId, patch, options);
        const [catalog, setCatalog] = React.useState(catalogCache.value);
        const [modelPane, setModelPane] = React.useState(null);
        const [modelSearch, setModelSearch] = React.useState('');
        const [moreMenuOpen, setMoreMenuOpen] = React.useState(false);
        const [parentContextOpen, setParentContextOpen] = React.useState(false);
        const [savedThreads, setSavedThreads] = React.useState(null);
        const [discardConfirm, setDiscardConfirm] = React.useState(false);
        const [promoteConfirm, setPromoteConfirm] = React.useState(false);
        const [promoteTitle, setPromoteTitle] = React.useState('');
        const [busyAction, setBusyAction] = React.useState(false);
        const [selectingModel, setSelectingModel] = React.useState(false);
        const [nativeReference, setNativeReference] = React.useState(null);
        const [panelVisible, setPanelVisible] = React.useState(() => {
          const docVisible = globalThis.document?.visibilityState !== 'hidden';
          const mountedSnap = ctx.sidebarRight?.mounted?.getSnapshot?.();
          return docVisible && (mountedSnap === undefined || mountedSnap === parentId);
        });
        const composingRef = React.useRef(false);
        const hydrateSeqRef = React.useRef(0);
        const syncSeqRef = React.useRef(0);
        const sideHistoryRef = React.useRef(null);
        const scrollRef = React.useRef(null);
        const followBottom = React.useRef(true);
        const composerRef = React.useRef(null);
        const catalogSeq = React.useRef(0);

        const refreshCatalog = React.useCallback(async () => {
          const seq = ++catalogSeq.current;
          try {
            const nextCatalog = await rpc.remote('models/catalog', {});
            if (seq === catalogSeq.current) {
              catalogCache.value = nextCatalog;
              setCatalog(nextCatalog);
              return nextCatalog;
            }
            return catalogCache.value;
          } catch (error) {
            if (seq !== catalogSeq.current || catalogCache.value) return null;
            store.update(stateKey, (prev) => ({
              ...prev,
              error: prev.error || `读取模型目录失败：${String(error?.message ?? error)}`,
            }));
            return null;
          }
        }, [stateKey]);

        React.useEffect(() => ctx.remote?.$on('llm/models-updated', () => { void refreshCatalog(); }), [refreshCatalog]);

        const syncSideEvents = React.useCallback(async (sideSessionId, deferHistoryWhileRunning = false) => {
          if (!sideSessionId) return;
          const seq = ++syncSeqRef.current;
          const parsed = await readSideExecution(rpc, sideSessionId, sideHistoryRef.current, deferHistoryWhileRunning);
          if (syncSeqRef.current !== seq) return;
          sideHistoryRef.current = parsed;
          const current = store.get(stateKey);
          const pending = current.pendingRequest;
          const settled = !parsed.running && pending
            && await rpc.sideChat('getForParent', { parentSessionId: parentId, threadId }).catch(() => null);
          if (syncSeqRef.current !== seq) return;
          const row = ctx.sessions?.list?.getSnapshot?.()?.byId?.[sideSessionId];
          const rowSelection = parsed.selectedModel
            ?? row?.projections?.values?.modelSelection?.next
            ?? row?.projections?.values?.modelSelection?.lastUsed
            ?? null;
          store.update(stateKey, (prev) => {
            if (prev.sideSessionId !== sideSessionId) return prev;
            const messages = mergePendingLocalMessages(prev.messages, parsed.messages, parsed.running);
            const selectedModel = prev.selectedModel ?? rowSelection;
            const hasRenamed = prev.hasRenamed || Boolean(row?.projections?.values?.title);
            const clearPending = settled?.active?.sideSessionId === sideSessionId && !settled.parentState?.pendingRequest
              && prev.pendingRequest === pending;
            const clearDraft = clearPending && settled.parentState?.draft === '' && settled.parentState.quotes.length === 0
              && composePromptText(prev.quotes, prev.draft) === pending.text;
            if (prev.messages === messages && prev.running === parsed.running
              && prev.selectedModel === selectedModel && prev.hasRenamed === hasRenamed && !clearPending) return prev;
            return {
              ...prev,
              messages,
              running: parsed.running,
              selectedModel,
              hasRenamed,
              ...(clearPending ? { pendingRequest: null } : {}),
              ...(clearDraft ? { draft: '', quotes: [], parentContext: null } : {}),
            };
          });
          return parsed.running;
        }, [stateKey, parentId, threadId]);

        const hydrateForParent = React.useCallback(async (force = false) => {
          if (!parentId) return;
          const seq = ++hydrateSeqRef.current;
          const current = store.get(stateKey);
          if (!force && current.hydrated && current.sideSessionId) {
            await syncSideEvents(current.sideSessionId).catch(() => {});
            return;
          }
          store.update(stateKey, {
            hydrateError: '',
            contextStatus: current.parentContext === undefined || current.contextStatus === 'failed' ? 'loading' : '',
          });
          const catalogTask = refreshCatalog();
          try {
            const info = await rpc.sideChat('getForParent', { parentSessionId: parentId, threadId, includeParentContext: true });
            const cat = await catalogTask;
            if (hydrateSeqRef.current !== seq) return;
            const active = info?.active ?? null;
            const lastModel = info?.lastModel ?? null;
            const pState = info?.parentState ?? null;
            const draftModel = pState?.selectedModel ?? lastModel;
            const restoredDraft = typeof pState?.draft === 'string' ? pState.draft : '';
            const restoredQuotes = Array.isArray(pState?.quotes) ? pState.quotes : [];
            const restoredPending = pState?.pendingRequest ?? null;
            const restoredFormalId = pState?.promotedFormalId ?? null;
            const restoredFormalTitle = typeof pState?.promotedTitle === 'string' ? pState.promotedTitle : '';
            const restoredContext = pState?.parentContext ?? null;

            if (active?.sideSessionId) {
              const realStatus = active.status === 'promoting' ? 'promoting' : 'active';
              store.update(stateKey, (prev) => ({
                ...prev,
                ...(prev.sideSessionId === active.sideSessionId ? {} : {
                  messages: [], running: false, hasRenamed: false, selectedModel: null,
                }),
                sideSessionId: active.sideSessionId,
                title: active.title?.replace(/^临时侧聊：/u, '') || prev.title,
                status: realStatus,
                draft: force ? restoredDraft : (prev.draft || restoredDraft),
                quotes: force ? restoredQuotes : (prev.quotes.length > 0 ? prev.quotes : restoredQuotes),
                pendingRequest: force ? restoredPending : (prev.pendingRequest ?? restoredPending),
                promotedFormalId: force ? restoredFormalId : (prev.promotedFormalId ?? restoredFormalId),
                promotedTitle: force ? restoredFormalTitle : (prev.promotedTitle || restoredFormalTitle),
                parentContext: restoredContext,
                parentContextUsed: active.parentContextUsed ?? null,
                contextStatus: info?.contextError ? 'failed' : '',
                hydrateError: '',
                hydrated: true,
              }));
              await syncSideEvents(active.sideSessionId).catch(() => {});
              if (hydrateSeqRef.current !== seq) return;
              const afterSync = store.get(stateKey);
              const chosen = afterSync.selectedModel ?? lastModel;
              const invalid = Boolean(chosen && cat && !catalogModel(cat, chosen));
              store.update(stateKey, (prev) => ({
                ...prev,
                selectedModel: invalid ? null : chosen,
                modelInvalid: invalid,
                error: invalid ? '原侧聊所选模型已不可用，请重新选择模型后再发送。' : prev.error,
              }));
            } else {
              const canPreselect = Boolean(draftModel && (!cat || catalogModel(cat, draftModel)));
              store.update(stateKey, (prev) => {
                const draft = force ? restoredDraft : (prev.draft || restoredDraft);
                const quotes = force ? restoredQuotes : (prev.quotes.length > 0 ? prev.quotes : restoredQuotes);
                const optedOut = !force && prev.parentContext === null && prev.contextStatus !== 'loading';
                const parentContext = optedOut ? null : restoredContext;
                const hasLocalDraft = draft.trim() !== '' || quotes.length > 0 || Boolean(parentContext);
                return {
                  ...prev,
                  sideSessionId: null,
                  status: restoredFormalId || prev.status === 'formal' ? 'formal' : info?.closed ? 'closed' : hasLocalDraft ? 'draft' : 'empty',
                  ...(force ? { messages: [], running: false, hasRenamed: false } : {}),
                  draft,
                  quotes,
                  parentContext,
                  parentContextUsed: null,
                  contextStatus: info?.contextError && !optedOut ? 'failed' : '',
                  pendingRequest: force ? restoredPending : (prev.pendingRequest ?? restoredPending),
                  promotedFormalId: force ? restoredFormalId : (prev.promotedFormalId ?? restoredFormalId),
                  promotedTitle: force ? restoredFormalTitle : (prev.promotedTitle || restoredFormalTitle),
                  selectedModel: prev.selectedModel ?? (canPreselect ? draftModel : null),
                  hydrateError: '',
                  hydrated: true,
                };
              });
            }
          } catch (error) {
            if (hydrateSeqRef.current !== seq) return;
            store.update(stateKey, (prev) => ({
              ...prev,
              hydrated: false,
              contextStatus: '',
              hydrateError: `读取侧聊状态失败：${String(error?.message ?? error)}`,
            }));
          }
        }, [parentId, threadId, stateKey, refreshCatalog, syncSideEvents]);

        React.useEffect(() => {
          void hydrateForParent();
          return () => {
            hydrateSeqRef.current += 1;
            syncSeqRef.current += 1;
            cancelScheduledDraft(stateKey, true);
          };
        }, [hydrateForParent, stateKey]);

        React.useEffect(() => {
          const recomputeVisible = () => {
            const docVisible = globalThis.document?.visibilityState !== 'hidden';
            const mountedSnap = ctx.sidebarRight?.mounted?.getSnapshot?.();
            const nextVisible = docVisible && (mountedSnap === undefined || mountedSnap === parentId);
            setPanelVisible(nextVisible);
          };
          recomputeVisible();
          const offMounted = typeof ctx.sidebarRight?.mounted?.subscribe === 'function'
            ? ctx.sidebarRight.mounted.subscribe(recomputeVisible)
            : null;
          const doc = globalThis.document;
          if (doc && typeof doc.addEventListener === 'function') {
            doc.addEventListener('visibilitychange', recomputeVisible);
          }
          return () => {
            if (offMounted) offMounted();
            if (doc && typeof doc.removeEventListener === 'function') {
              doc.removeEventListener('visibilitychange', recomputeVisible);
            }
          };
        }, [parentId]);

        const transcriptVisible = panelVisible && (tabInfo?.tab?.visible ?? true);
        React.useEffect(() => {
          if (transcriptVisible && s.sideSessionId) void syncSideEvents(s.sideSessionId).catch(() => {});
        }, [transcriptVisible, s.sideSessionId, syncSideEvents]);

        const hasNativeTranscript = typeof props.SessionProvider === 'function'
          && typeof props.renderSlot === 'function'
          && (ctx.slots.snapshot?.('factory:conversation.content')?.length ?? 0) > 0;
        const retainNativeSession = transcriptVisible || s.running;
        const showNativeTranscript = transcriptVisible && !!s.sideSessionId
          && nativeReference?.sessionId === s.sideSessionId && hasNativeTranscript;
        React.useEffect(() => {
          if (transcriptVisible && s.hydrated && !busyAction && s.status !== 'promoting') {
            composerRef.current?.focus();
          }
        }, [transcriptVisible, showNativeTranscript, parentId, s.hydrated, busyAction, s.status]);

        React.useEffect(() => {
          if (transcriptVisible) return;
          setModelPane(null);
          setModelSearch('');
        }, [transcriptVisible]);

        React.useEffect(() => {
          if (!hasNativeTranscript || !retainNativeSession || !s.sideSessionId || !ctx.sessions?.retain) return undefined;
          let reference;
          let disposed = false;
          try {
            reference = ctx.sessions.retain(s.sideSessionId, { source: 'xlink-side-chat', facets: { conversation: true } });
            void reference.ready.then(() => {
              if (!disposed) setNativeReference(reference);
            }).catch(() => {});
          } catch {
            // Committed history still loads through the existing RPC path.
          }
          return () => {
            disposed = true;
            setNativeReference((current) => current === reference ? null : current);
            reference?.release();
          };
        }, [retainNativeSession, s.sideSessionId, hasNativeTranscript]);

        React.useEffect(() => {
          if (!showNativeTranscript && transcriptVisible && followBottom.current && scrollRef.current) {
            scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
          }
        }, [showNativeTranscript, transcriptVisible, parentId, s.messages, s.running]);

        React.useEffect(() => {
          if (!parentId || !s.sideSessionId || !s.running) return undefined;
          let reading = false;
          const timer = globalThis.setInterval(() => {
            if (reading) return;
            reading = true;
            void syncSideEvents(s.sideSessionId, hasNativeTranscript).catch(() => {}).finally(() => { reading = false; });
          }, 800);
          return () => globalThis.clearInterval(timer);
        }, [parentId, s.sideSessionId, s.running, hasNativeTranscript, syncSideEvents]);

        const availableGroups = React.useMemo(() => {
          const groups = catalog?.groups ?? [];
          const q = modelSearch.trim().toLowerCase();
          if (!q) return groups;
          return groups
            .map((g) => ({
              ...g,
              models: g.models.filter(
                (m) =>
                  String(m.name ?? '').toLowerCase().includes(q) ||
                  String(m.id ?? '').toLowerCase().includes(q) ||
                  String(g.name ?? '').toLowerCase().includes(q),
              ),
            }))
            .filter((g) => g.models.length > 0);
        }, [catalog, modelSearch]);

        const totalModelsCount = (catalog?.groups ?? []).reduce((sum, g) => sum + (g.models?.length ?? 0), 0);
        const hasCompletedReply = s.messages.some((m) => m.role === 'assistant' && m.text);
        const selectedEntry = catalogModel(catalog, s.selectedModel);
        const reasoning = selectedEntry?.reasoning;
        const selectedEffort = s.selectedModel?.reasoningEffort;
        const modelName = selectedEntry?.name ?? s.selectedModel?.model ?? '选择模型';
        const currentEffort = effortLabel(reasoning, selectedEffort ?? reasoning?.defaultEffort);
        const providerName = catalog?.groups?.find((group) => group.id === s.selectedModel?.provider)?.name
          ?? s.selectedModel?.provider;
        const finished = s.status === 'closed' || Boolean(threadId && s.status === 'formal');
        const modelLocked = s.running || busyAction || selectingModel || !s.hydrated || s.status === 'promoting' || finished;
        const hasQuestion = s.draft.trim() !== '' || s.quotes.length > 0;
        const sendDisabled = modelLocked || Boolean(s.contextStatus) || Boolean(blocked) || !hasQuestion;

        const openMoreMenu = () => {
          setMoreMenuOpen(!moreMenuOpen);
          if (moreMenuOpen) return;
          setSavedThreads(null);
          void rpc.sideChat('listForParent', { parentSessionId: parentId }).then((result) => {
            setSavedThreads(result.threads.filter((saved) => (saved.threadId ?? undefined) !== threadId));
          }).catch(() => setSavedThreads('读取已保存的侧聊失败'));
        };

        const openNewThread = () => {
          if (tabInfo?.tab?.actions?.openTab) tabInfo.tab.actions.openTab(TAB_KIND);
          else ctx.sidebarRight?.openTab?.(TAB_KIND);
        };

        const closeModelMenu = () => {
          setModelPane(null);
          setModelSearch('');
        };

        const handlePickModel = async (selection, setup = false) => {
          if (modelLocked) return;
          closeModelMenu();
          if (sameRoute(s.selectedModel, selection) && selectedEffort === selection.reasoningEffort) return;
          setSelectingModel(true);
          try {
            if (s.sideSessionId) {
              await rpc.sideChat('selectModel', { sessionId: s.sideSessionId, ...selection });
            } else {
              await persistState({ selectedModel: selection }, { throwOnError: true });
            }
            store.update(stateKey, (prev) => ({ ...prev, selectedModel: selection, modelInvalid: false, error: '' }));
          } catch (error) {
            if (setup) throw error;
            store.update(stateKey, (prev) => ({
              ...prev,
              error: `保存侧聊模型设置失败：${String(error?.message ?? error)}`,
            }));
          } finally {
            setSelectingModel(false);
          }
        };

        const resolveParentLocation = () => {
          const wsSnap = ctx.workspaces?.list?.getSnapshot?.();
          const ws = (wsSnap?.items ?? []).find((item) => Array.isArray(item.sessionIds) && item.sessionIds.includes(parentId));
          if (ws?.workspaceId) return { workspaceId: ws.workspaceId };
          const cwd = ctx.sessions?.list?.getSnapshot?.()?.byId?.[parentId]?.cwd;
          return cwd ? { cwd } : {};
        };

        const preparePermissions = async () => {
          if (!parentId || modelLocked || s.sideSessionId) return;
          setBusyAction(true);
          try {
            if (gemini) await persistState({ selectedModel: s.selectedModel }, { throwOnError: true });
            const { active } = await rpc.sideChat('getForParent', {
              parentSessionId: parentId, threadId, ...resolveParentLocation(), preparePermissions: true,
            });
            if (!active?.sideSessionId) throw new Error('此侧聊已关闭，请重新打开。');
            store.update(stateKey, { sideSessionId: active.sideSessionId, status: active.status, error: '' });
          } catch (error) {
            store.update(stateKey, { error: `打开权限失败：${String(error?.message ?? error)}` });
          } finally {
            setBusyAction(false);
          }
        };

        const handleSend = async () => {
          if (!parentId || sendDisabled) return;
          const promptText = composePromptText(s.quotes, s.draft);
          if (!promptText) return;
          if (utf8Bytes(s.draft) > MAX_DRAFT_BYTES) {
            store.update(stateKey, (prev) => ({
              ...prev,
              error: `草稿超过 ${MAX_DRAFT_BYTES} 字节 UTF-8 上限，请缩短后再发送。`,
            }));
            return;
          }
          if (utf8Bytes(promptText) > MAX_PROMPT_BYTES) {
            store.update(stateKey, (prev) => ({
              ...prev,
              error: `发送内容超过 ${MAX_PROMPT_BYTES} 字节 UTF-8 上限，请缩短引用或草稿后再发送。`,
            }));
            return;
          }
          if (!s.selectedModel) {
            store.update(stateKey, (prev) => ({ ...prev, error: '请先选择一个可用模型。' }));
            return;
          }
          cancelScheduledDraft(stateKey);
          followBottom.current = true;
          setBusyAction(true);
          const reqId = s.pendingRequest?.text === promptText && s.pendingRequest?.requestId
            ? s.pendingRequest.requestId
            : nextId();
          const pendingRequest = { requestId: reqId, text: promptText, createdAt: Date.now() };
          store.update(stateKey, (prev) => ({ ...prev, pendingRequest, error: '' }));
          try {
            const latestCat = await refreshCatalog();
            const latestModel = catalogModel(latestCat, s.selectedModel);
            if (latestCat && !latestModel) {
              store.update(stateKey, (prev) => ({
                ...prev,
                selectedModel: null,
                modelInvalid: true,
                error: '所选模型当前已不可用，已保留草稿，请重新选择模型。',
              }));
              return;
            }
            if (latestCat && !supportsEffort(latestModel, selectedEffort)) {
              store.update(stateKey, (prev) => ({
                ...prev,
                error: '所选思考强度已不可用，已保留草稿，请在模型菜单中重新选择。',
              }));
              return;
            }
            const loc = resolveParentLocation();
            const titleText = extractTitle(s.draft.trim() || s.quotes[0]?.text || '');
            await persistState(
              {
                draft: s.draft,
                quotes: s.quotes,
                pendingRequest,
              },
              { throwOnError: true },
            );
            const res = await rpc.sideChat('send', {
              parentSessionId: parentId,
              threadId,
              ...(s.sideSessionId ? { sideSessionId: s.sideSessionId } : {}),
              ...loc,
              requestId: reqId,
              content: [{ type: 'text', text: promptText }],
              title: titleText,
              model: s.selectedModel,
            });
            store.update(stateKey, (prev) => {
              const localId = `local-${reqId}`;
              const hasLocal = prev.messages.some((m) => m.id === localId);
              return {
                ...prev,
                sideSessionId: res.sideSessionId,
                title: prev.title || titleText,
                status: 'active',
                draft: '', quotes: [], parentContext: null, pendingRequest: null,
                parentContextUsed: res.parentContextUsed ?? prev.parentContextUsed,
                running: true,
                hasRenamed: true,
                promotedFormalId: null,
                promotedTitle: '',
                messages: res.alreadyAdmitted || hasLocal
                  ? prev.messages
                  : [...prev.messages, { id: localId, role: 'user', text: promptText, requestId: reqId }],
              };
            });
            await syncSideEvents(res.sideSessionId).catch(() => {});
          } catch (error) {
            if (error.details?.sideSessionId) {
              store.update(stateKey, { sideSessionId: error.details.sideSessionId, status: 'active' });
            }
            const message = `发送失败：${String(error?.message ?? error)}`;
            store.update(stateKey, (prev) => ({
              ...prev,
              ...(error.code === 'side-chat/request-failed' && prev.pendingRequest?.requestId === reqId ? { pendingRequest: null } : {}),
              accessError: ['confirmation_required', 'needs_login', 'resume_failed', 'binding_missing'].includes(error.code) ? message : '',
              error: message,
            }));
          } finally {
            setBusyAction(false);
          }
        };

        const handleStop = async () => {
          if (!s.sideSessionId) return;
          try {
            await rpc.remote('session/cancel', { request: { sessionId: s.sideSessionId } });
            await syncSideEvents(s.sideSessionId).catch(() => {});
          } catch (error) {
            store.update(stateKey, (prev) => ({
              ...prev,
              error: `停止失败：${String(error?.message ?? error)}`,
            }));
          }
        };

        const handleDiscard = async () => {
          if (selectingModel) return;
          setDiscardConfirm(false);
          setMoreMenuOpen(false);
          cancelScheduledDraft(stateKey);
          if (!s.sideSessionId) {
            await persistState({
              draft: '',
              quotes: [],
                dropParentContext: true,
              pendingRequest: null,
              selectedModel: null,
              promotedFormalId: null,
              promotedTitle: '',
            });
            store.update(stateKey, () => ({ ...store.emptyState(), hydrated: true, selectedModel: s.selectedModel }));
            if (threadId) tabInfo?.tab?.actions?.close();
            return;
          }
          setBusyAction(true);
          try {
            await rpc.sideChat('discard', { sideSessionId: s.sideSessionId });
            store.update(stateKey, () => ({
              ...store.emptyState(), hydrated: true, selectedModel: s.selectedModel, status: threadId ? 'closed' : 'empty',
            }));
            if (threadId) tabInfo?.tab?.actions?.close();
          } catch (error) {
            store.update(stateKey, (prev) => ({
              ...prev,
              error: `丢弃侧聊失败：${String(error?.message ?? error)}`,
            }));
          } finally {
            setBusyAction(false);
          }
        };

        const openPromoteConfirm = () => {
          setMoreMenuOpen(false);
          const firstUser = s.messages.find((m) => m.role === 'user');
          setPromoteTitle(extractPromoteTitle(firstUser?.text ?? '正式会话'));
          setPromoteConfirm(true);
        };

        const handlePromote = async (explicitTitle) => {
          if (!s.sideSessionId || busyAction || selectingModel) return;
          if (s.running) {
            store.update(stateKey, (prev) => ({
              ...prev,
              error: '生成中请先等待本轮完成或停止后再转为正式会话。',
            }));
            return;
          }
          setBusyAction(true);
          const nextTitle = (typeof explicitTitle === 'string' ? explicitTitle : promoteTitle).trim() || '正式会话';
          store.update(stateKey, (prev) => ({ ...prev, status: 'promoting', error: '' }));
          try {
            const res = await rpc.sideChat('promote', {
              sideSessionId: s.sideSessionId,
              title: nextTitle,
            });
            setPromoteConfirm(false);
            if (res.alreadyFormal) {
              await hydrateForParent(true);
              return;
            }
            store.update(stateKey, (prev) => ({
              ...prev,
              sideSessionId: null,
              status: 'formal',
              messages: [],
              quotes: [],
              draft: '',
              pendingRequest: null,
              running: false,
              hasRenamed: false,
              promotedFormalId: res.formalSessionId,
              promotedTitle: nextTitle,
            }));
          } catch (error) {
            const known = isKnownPromoteFailure(error?.code);
            store.update(stateKey, (prev) => ({
              ...prev,
              ...(known ? { status: 'active' } : {}),
              error: `转为正式会话失败：${String(error?.message ?? error)}`,
            }));
            if (error?.code === 'side-chat/already-formal') {
              // 另一个窗口/上一次请求已完成转正：关闭确认框并强制重新水合，拿到正式会话横幅与状态。
              setPromoteConfirm(false);
              void hydrateForParent(true);
            }
          } finally {
            setBusyAction(false);
          }
        };

        const openModelSettings = () => {
          try {
            const entry = ctx.slots?.entriesOfSlot?.('sidebar.settings')?.[0];
            const shellStore = entry?.options?.store;
            const instance = typeof shellStore?.create === 'function' ? shellStore.create() : shellStore;
            if (typeof instance?.actions?.openSection === 'function') {
              instance.actions.openSection('models');
              return;
            }
            if (typeof instance?.actions?.open === 'function') {
              instance.actions.open();
              return;
            }
          } catch {
            // 回退到打开宿主配置文件文档
          }
          void rpc.remote('settings/openSettingsDocument', {}).catch((error) => {
            store.update(stateKey, (prev) => ({
              ...prev,
              error: `无法打开模型设置：${String(error?.message ?? error)}`,
            }));
          });
        };

        const handleRootKeyDown = (ev) => {
          if (ev.key !== 'Escape') return;
          if (moreMenuOpen || discardConfirm || promoteConfirm) {
            ev.stopPropagation();
            setMoreMenuOpen(false);
            setDiscardConfirm(false);
            setPromoteConfirm(false);
          }
        };

        if (!parentId) {
          return e('div', { className: 'xsc-root' }, e('div', { className: 'xsc-empty' }, '请先打开一个主会话。'));
        }

        let modelItems = [];
        if (modelPane === 'model') {
          modelItems = availableGroups.flatMap((group) => [
            { type: 'label', id: 'provider:' + group.id, text: group.name ?? group.id },
            ...group.models.map((model) => {
              const route = { provider: group.id, model: model.id };
              const active = sameRoute(s.selectedModel, route);
              const preserve = active && supportsEffort(model, selectedEffort);
              return {
                id: JSON.stringify([group.id, model.id]), label: model.name ?? model.id, active,
                disabled: modelLocked, pick: () => void handlePickModel(preserve ? s.selectedModel : route),
              };
            }),
          ]);
        } else if (modelPane === 'effort' && reasoning?.efforts?.length) {
          const { provider, model } = s.selectedModel;
          modelItems = [{ name: effortLabel(reasoning, undefined) }, ...reasoning.efforts].map((level) => ({
            id: level.id === undefined ? 'default' : 'effort:' + level.id,
            label: level.name, active: level.id === selectedEffort, disabled: modelLocked,
            pick: () => void handlePickModel({ provider, model, ...(level.id === undefined ? {} : { reasoningEffort: level.id }) }),
          }));
        } else if (modelPane === 'root') {
          modelItems = [{
            id: 'model', label: modelMenuLine('模型', modelName), pick: () => setModelPane('model'),
          }];
          if (reasoning?.efforts?.length) modelItems.push({
            id: 'effort', label: modelMenuLine('思考强度', currentEffort), pick: () => setModelPane('effort'),
          });
        }
        const modelMenuOpen = transcriptVisible && modelPane !== null;
        const modelPicker = e(Menu, {
          className: 'xsc-model-wrap', listClassName: 'xsc-model-menu',
          side: 'top', align: 'end', portal: true, autoFocus: true,
          open: modelMenuOpen,
          items: modelItems,
          selectedId: modelItems.find((item) => item.active)?.id,
          search: modelPane === 'model' ? {
            label: '搜索模型…', clearLabel: '清除搜索', emptyMessage: '无匹配模型', value: modelSearch, onChange: setModelSearch,
          } : undefined,
          onClose: closeModelMenu,
          onSelect: (id) => modelItems.find((item) => item.id === id)?.pick?.(),
          anchor: e('button', {
            type: 'button', className: 'xsc-model-trigger', 'aria-haspopup': 'menu', 'aria-expanded': modelMenuOpen,
            disabled: modelLocked,
            'aria-label': s.selectedModel ? `选择模型，当前 ${[modelName, providerName, currentEffort].filter(Boolean).join('，')}` : '选择模型',
            title: [modelName, providerName, currentEffort].filter(Boolean).join(' · '),
            onClick: () => {
              if (modelMenuOpen) closeModelMenu();
              else {
                setModelPane(selectedEntry ? 'root' : 'model');
                void refreshCatalog();
              }
            },
          }, e('span', { className: 'xsc-model-label' }, modelName),
          currentEffort ? e('span', { className: 'xsc-model-effort' }, currentEffort) : null,
          e(IconChevronDownOutlineRegular, { size: 12 })),
        });
        const sendLabel = s.running ? '停止生成' : '发送';
        const primaryDisabled = !s.running && (sendDisabled || totalModelsCount === 0 || !s.selectedModel);
        const removeParentContext = async () => {
          try {
            await persistState({ dropParentContext: true }, { throwOnError: true });
            store.update(stateKey, { parentContext: null, contextStatus: '' });
            setParentContextOpen(false);
          } catch { /* persistState reports the failure and the snapshot remains visible. */ }
        };
        const contextCaption = (turns, summary, truncated) =>
          `主会话上下文 · ${turns ? `${turns} 轮` : '摘要'}${turns && summary ? '及摘要' : ''}${truncated ? ' · 已裁剪' : ''}`;
        const composer = (renderPermission) => e('div', { className: 'xsc-footer' },
          s.parentContext || s.quotes.length > 0
            ? e(
                'div',
                { className: 'xsc-quotes' },
                s.parentContext ? e('div', { className: 'xsc-quote-card' },
                  e('div', { className: 'xsc-quote-head' },
                    e(Button, {
                      type: 'button', size: 'sm', 'aria-expanded': parentContextOpen,
                      onClick: () => setParentContextOpen((open) => !open),
                    }, contextCaption(s.parentContext.totalTurns, s.parentContext.summary, s.parentContext.truncated)),
                    e(Button, {
                      type: 'button', size: 'sm', disabled: busyAction || s.running,
                      onClick: () => void removeParentContext(),
                    }, '移除'),
                  ),
                  parentContextOpen ? e('div', { className: 'xsc-quote-body', tabIndex: 0 },
                    [...(s.parentContext.previewTruncated ? ['此处仅预览部分历史。'] : []),
                      s.parentContext.summary, ...s.parentContext.turns].filter(Boolean).join('\n\n'),
                  ) : null,
                ) : null,
                s.quotes.map((q, index) =>
                  e(
                    'div',
                    { key: q.id, className: 'xsc-quote-card' },
                    e(
                      'div',
                      { className: 'xsc-quote-head' },
                      e(
                        'button',
                        {
                          type: 'button',
                          className: 'xsc-icon-btn',
                          'aria-expanded': Boolean(q.expanded),
                          onClick: () =>
                            store.update(stateKey, (prev) => ({
                              ...prev,
                              quotes: prev.quotes.map((item) =>
                                item.id === q.id ? { ...item, expanded: !item.expanded } : item,
                              ),
                            })),
                        },
                        `引用 ${index + 1}（${q.bytes} B）${q.expanded ? '收起' : '展开'}`,
                      ),
                      e(
                        'button',
                        {
                          type: 'button',
                          className: 'xsc-icon-btn',
                          disabled: busyAction || s.contextStatus === 'loading' || s.status === 'promoting',
                          onClick: () => {
                            const updated = store.update(stateKey, (prev) => ({
                              ...prev,
                              quotes: prev.quotes.filter((item) => item.id !== q.id),
                            }));
                            void persistState({ quotes: updated.quotes });
                          },
                        },
                        '移除',
                      ),
                    ),
                    q.expanded ? e('div', { className: 'xsc-quote-body' }, q.text) : null,
                  ),
                ),
              )
            : null,

          e(
            'div',
            { className: 'xsc-composer' },
            e('textarea', {
              className: 'xsc-textarea',
              ref: composerRef,
              'aria-label': '侧聊问题',
              value: s.draft,
              disabled: busyAction || (gemini && s.running && Boolean(s.pendingRequest)) || finished || s.status === 'promoting' || !s.hydrated,
              placeholder: '输入侧聊问题…',
              onCompositionStart: () => { composingRef.current = true; },
              onCompositionEnd: () => { composingRef.current = false; },
              onChange: (ev) => {
                const nextDraft = ev.target.value;
                const tooLarge = utf8Bytes(nextDraft) > MAX_DRAFT_BYTES;
                store.update(stateKey, (prev) => {
                  const draftError = tooLarge
                    ? `草稿超过 ${MAX_DRAFT_BYTES} 字节 UTF-8 上限，请缩短后再发送。`
                    : prev.error.startsWith('草稿超过 ') ? '' : prev.error;
                  return { ...prev, draft: nextDraft, error: draftError };
                });
                if (tooLarge) cancelScheduledDraft(stateKey);
                else scheduleDraftPersist(parentId, threadId, nextDraft);
              },
              onKeyDown: (ev) => {
                if (
                  ev.key === 'Enter' &&
                  !ev.shiftKey &&
                  !ev.ctrlKey &&
                  !ev.metaKey &&
                  !ev.altKey &&
                  !composingRef.current &&
                  !ev.nativeEvent?.isComposing
                ) {
                  ev.preventDefault();
                  void handleSend();
                }
              },
            }),
            e('div', { className: 'xsc-composer-actions' },
              renderPermission?.(modelLocked, onAccessReady) ?? (hasNativeTranscript && !finished && !s.sideSessionId
                ? e(Button, { type: 'button', size: 'sm', disabled: modelLocked, onClick: () => void preparePermissions() },
                    e(PermissionIconWorkspaceWriteMedium), gemini ? 'Gemini 权限' : '审核权限')
                : null),
              modelPicker,
              !finished && (s.sideSessionId || threadId) && props.renderSlot?.(GEMINI_SETUP_SLOT, {
                sessionId: s.sideSessionId ?? `session-xlink-side-${threadId}`,
                parentSessionId: !s.sideSessionId && threadId ? parentId : undefined,
                onSelect: (selection) => handlePickModel(selection, true),
                locked: modelLocked,
                needed: catalog && !catalog.groups?.some(({ id, models }) => id === GEMINI_PROVIDER && models.length),
              }),
              !finished && !s.sideSessionId && !threadId && catalog
                && !catalog.groups?.some(({ id, models }) => id === GEMINI_PROVIDER && models.length)
                && e('span', null, '可在工作台加载 Gemini 模型，或在新建侧聊中加载。'),
              e(Tooltip, {
                label: sendLabel, side: 'top', delayMs: 500, portal: true, disabled: primaryDisabled,
              }, e('button', {
                type: 'button', className: 'xsc-send', 'aria-label': sendLabel,
                'aria-busy': !s.running && busyAction,
                disabled: primaryDisabled,
                onMouseDown: (event) => event.preventDefault(),
                onClick: () => s.running ? void handleStop() : void handleSend(),
              }, s.running ? e(IconStopFillRegular, { size: 16 }) : busyAction ? '…' :
                e('svg', { width: 16, height: 16, viewBox: '0 0 16 16', 'aria-hidden': true },
                  e('path', { d: 'M8 14V2.5M2.5 8 8 2.5 13.5 8', fill: 'none', stroke: 'currentColor', strokeWidth: 2, strokeLinecap: 'round', strokeLinejoin: 'round' }),
                ),
              )),
            ),
          ),
        );

        return e(
          'div',
          { className: 'xsc-root', onKeyDown: handleRootKeyDown },
          // 顶部栏
          e(
            'div',
            { className: 'xsc-header' },
            e('span', { className: 'xsc-badge' }, '临时侧聊'),
            e(
              'div',
              { className: 'xsc-menu-wrap' },
              e(
                'button',
                {
                  type: 'button',
                  className: 'xsc-icon-btn',
                  'aria-label': '更多操作',
                  'aria-haspopup': 'menu',
                  'aria-expanded': moreMenuOpen,
                  onClick: openMoreMenu,
                },
                '⋯',
              ),
              moreMenuOpen
                ? e(
                    'div',
                    { className: 'xsc-menu', role: 'menu' },
                    hasCompletedReply ? e('button', {
                      type: 'button',
                      className: 'xsc-menu-item',
                      disabled: modelLocked,
                      title: s.running ? '生成中请先等待回复或停止' : undefined,
                      onClick: openPromoteConfirm,
                    }, '转为正式会话') : null,
                    e(
                      'button',
                      {
                        type: 'button',
                        className: 'xsc-menu-item',
                        disabled: s.contextStatus === 'loading' || (!hasPendingOrActive(s) && s.messages.length === 0),
                        onClick: () => {
                          setMoreMenuOpen(false);
                          if (s.sideSessionId || s.messages.length > 0 || s.quotes.length > 0 || s.draft.trim() !== '') {
                            setDiscardConfirm(true);
                          } else {
                            void handleDiscard();
                          }
                        },
                      },
                      '丢弃侧聊',
                    ),
                    Array.isArray(savedThreads)
                      ? savedThreads.map((saved) => e('button', {
                        key: saved.threadId ?? 'legacy',
                        type: 'button',
                        className: 'xsc-menu-item',
                        onClick: () => {
                          setMoreMenuOpen(false);
                          openSavedThread(parentId, saved.threadId ?? undefined);
                        },
                      }, `恢复侧聊 · ${saved.title}`))
                      : e('div', { className: 'xsc-menu-item', role: 'status' }, savedThreads ?? '正在读取侧聊…'),
                  )
                : null,
            ),
            e('button', {
              type: 'button', className: 'xsc-icon-btn', 'aria-label': '新建侧聊', title: '新建侧聊', onClick: openNewThread,
            }, '+'),
          ),
          e('div', { className: parentRunning ? 'xsc-parent-status' : undefined, role: 'status' },
            parentRunning ? '主会话仍在运行' : null,
          ),

          // 对话主体
          e(
            'div',
            {
              className: showNativeTranscript ? 'xsc-body xsc-body-native' : 'xsc-body',
              ref: scrollRef,
              onScroll: (event) => {
                const scroller = event.currentTarget;
                followBottom.current = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= 36;
              },
            },
            s.contextStatus ? e('div', { className: 'xsc-banner', role: 'status' },
              s.contextStatus === 'loading' ? '正在读取主会话上下文…' : '读取主会话上下文失败。',
              s.contextStatus === 'failed' ? e('div', { className: 'xsc-actions' },
                e(Button, { type: 'button', size: 'sm', onClick: () => void hydrateForParent(true) }, '重试'),
                e(Button, { type: 'button', size: 'sm', onClick: () => void removeParentContext() }, '不带上下文'),
              ) : null,
            ) : null,
            s.parentContextUsed ? e('div', { className: 'xsc-parent-status' },
              contextCaption(s.parentContextUsed.turns, s.parentContextUsed.summary, s.parentContextUsed.truncated),
            ) : null,
            s.hydrateError
              ? e(
                  'div',
                  { className: 'xsc-error', role: 'alert' },
                  e('span', null, s.hydrateError),
                  e(
                    'button',
                    {
                      type: 'button',
                      className: 'xsc-icon-btn',
                      onClick: () => void hydrateForParent(),
                    },
                    '重试加载',
                  ),
                )
              : null,
            s.status === 'promoting' && s.sideSessionId
              ? e(
                  'div',
                  { className: 'xsc-banner' },
                  e('span', null, '上次转正尚未确认完成，请重试以恢复或确认正式会话。'),
                  e(
                    'button',
                    {
                      type: 'button',
                      className: 'xsc-primary-btn',
                      disabled: busyAction || s.running,
                      onClick: () => {
                        const firstUser = s.messages.find((m) => m.role === 'user');
                        void handlePromote(extractPromoteTitle(firstUser?.text ?? '正式会话'));
                      },
                    },
                    busyAction ? '恢复中…' : s.running ? '生成中…' : '重试转正',
                  ),
                )
              : null,
            s.promotedFormalId
              ? e(
                  'div',
                  { className: 'xsc-banner' },
                  e('span', null, `已转为正式会话「${s.promotedTitle}」`),
                  e(
                    'div',
                    { className: 'xsc-actions' },
                    e(
                      'button',
                      {
                        type: 'button',
                        className: 'xsc-icon-btn',
                        onClick: () => ctx.get?.('uiWorkspace')?.openSession?.(s.promotedFormalId),
                      },
                      '打开',
                    ),
                    e(
                      'button',
                      {
                        type: 'button',
                        className: 'xsc-icon-btn',
                        onClick: () => {
                          store.update(stateKey, (prev) => ({ ...prev, promotedFormalId: null, promotedTitle: '' }));
                          void persistState({ clearPromotedBanner: true });
                        },
                      },
                      '关闭',
                    ),
                  ),
                )
              : null,
            totalModelsCount === 0 && catalog
              ? e(
                  'div',
                  { className: 'xsc-banner' },
                  e('span', null, '当前实例没有可用模型，请先配置模型后再试。'),
                  e(
                    'button',
                    {
                      type: 'button',
                      className: 'xsc-icon-btn',
                      onClick: openModelSettings,
                    },
                    '前往模型设置',
                  ),
                )
              : null,
            s.saveWarning
              ? e(
                  'div',
                  { className: 'xsc-banner', role: 'status' },
                  e('span', null, s.saveWarning),
                  e(
                    'button',
                    {
                      type: 'button',
                      className: 'xsc-icon-btn',
                      onClick: () => store.update(stateKey, (prev) => ({ ...prev, saveWarning: '' })),
                    },
                    '关闭',
                  ),
                )
              : null,
            s.error
              ? e(
                  'div',
                  { className: 'xsc-error', role: 'alert' },
                  e('span', null, s.error),
                  e(
                    'button',
                    {
                      type: 'button',
                      className: 'xsc-icon-btn',
                      onClick: () => store.update(stateKey, (prev) => ({ ...prev, error: '' })),
                    },
                    '关闭',
                  ),
                )
              : null,
            showNativeTranscript ? null : s.messages.map((msg) => {
              if (msg.role === 'user') {
                const { quotes, end } = readSentQuotes(msg.text);
                return e(UserMessageBubble, { key: msg.id, className: 'xsc-user' },
                  end ? e(SentQuotes, { quotes }) : null, msg.text.slice(end),
                );
              }
              if (msg.role === 'assistant') return e(AssistantReply, { key: msg.id, message: msg });
              return e('div', { key: msg.id, className: 'xsc-turn-status', role: 'status' }, msg.text);
            }),
            showNativeTranscript ? null : s.running
              ? e('div', { className: 'xsc-turn-status', role: 'status' }, '正在生成回复…')
              : s.messages.length === 0 && !s.promotedFormalId
                ? e('div', { className: 'xsc-empty' }, finished ? '这个侧聊已结束。' : '输入问题，或从主会话添加引用。') : null,
            discardConfirm
              ? e(
                  'div',
                  { className: 'xsc-modal-box' },
                  e('div', null, '确定丢弃当前临时侧聊？主会话不受影响。'),
                  e(
                    'div',
                    { className: 'xsc-actions' },
                    e('button', { type: 'button', className: 'xsc-icon-btn', onClick: () => setDiscardConfirm(false) }, '取消'),
                    e('button', { type: 'button', className: 'xsc-primary-btn', onClick: () => void handleDiscard() }, '确认丢弃'),
                  ),
                )
              : null,
            promoteConfirm
              ? e(
                  'div',
                  { className: 'xsc-modal-box' },
                  e('div', null, '转正会保留问答与模型。转正后的会话以文本模式继续。'),
                  e('input', {
                    type: 'text',
                    className: 'xsc-input',
                    value: promoteTitle,
                    placeholder: '输入正式会话标题',
                    onChange: (ev) => setPromoteTitle(ev.target.value),
                  }),
                  e(
                    'div',
                    { className: 'xsc-actions' },
                    e('button', { type: 'button', className: 'xsc-icon-btn', onClick: () => setPromoteConfirm(false) }, '取消'),
                    e(
                      'button',
                      { type: 'button', className: 'xsc-primary-btn', disabled: busyAction, onClick: () => void handlePromote() },
                      busyAction ? '转正中…' : '确认转正',
                    ),
                  ),
                )
              : null,
            showNativeTranscript
              ? e(props.SessionProvider, { key: s.sideSessionId, session: nativeReference },
                  e(SideComposer.Provider, { value: composer }, props.renderSlot(TRANSCRIPT_SLOT, {})))
              : null,
          ),
          showNativeTranscript ? null : composer(),
        );
      }

      ctx.effect(() => ctx.slots.inject('conversation.input.dock', () =>
        ctx.slots.register({ name: 'conversation.input.dock', id: 'xlink-side-chat-composer' }, NativeComposerDock),
      ), 'xlink-side-chat: composer dock');


      ctx.effect(() => ctx.slots.inject('conversation.session.header.utilities', () =>
        ctx.slots.register({ name: 'conversation.session.header.utilities', id: 'xlink-side-chat-open', order: 20 }, OpenSideChatButton),
      ), 'xlink-side-chat: header button');

      ctx.effect(() => ctx.inputTriggers.registerSource({
        trigger: '/',
        name: 'xlink-side-chat',
        showGroupTitle: false,
        async candidates({ sessionId }, { query, position }) {
          return position === 'leading' && isCurrentParent(sessionId) && 'side'.startsWith(query.trim().toLowerCase())
            ? [{ name: 'side', label: '侧边对话', description: '打开侧聊或带上一个新问题' }] : [];
        },
        onPick({ session: { sessionId } }) {
          if (!isCurrentParent(sessionId)) return undefined;
          const scope = ctx.sessions?.scope?.(sessionId);
          const input = sessionInput(scope);
          if (input?.state.getSnapshot()?.attachmentIds?.length) {
            input.notify('error', SIDE_TEXT_ONLY);
            return 'handled';
          }
          // The native slash menu handles Enter before submission adjudication.
          if (scope?.bail(scope, 'slash/input-consume-token', { guard: { kind: 'bare-token', token: '/side' } })) {
            void openSideEntry(sessionId).catch(() => {});
            return 'handled';
          }
          return sideClaim(sessionId);
        },
        matchSpace: ({ sessionId }, token) => token === '/side' && isCurrentParent(sessionId) ? sideClaim(sessionId) : undefined,
        async matchClaim({ sessionId }, token) {
          return token === '/side' && isCurrentParent(sessionId) ? sideClaim(sessionId).claim : undefined;
        },
        async matchEnter({ sessionId }, line, _signal, { attachments }) {
          if (!/^\/side(?:\s|$)/u.test(line) || !isCurrentParent(sessionId)) return undefined;
          if (attachments > 0) throw new Error(SIDE_TEXT_ONLY);
          return sideClaim(sessionId);
        },
      }), 'xlink-side-chat: slash command');

      const sideShortcut = { code: 'KeyS', modifiers: ['primary', 'alt'] };
      ctx.effect(() => ctx.shortcuts.register({
        id: 'xlink-side-chat.open',
        label: () => '打开侧边对话',
        aliases: ['side'],
        defaults: {
          'web:windows': sideShortcut, 'web:macos': sideShortcut,
          'desktop:windows': sideShortcut, 'desktop:macos': sideShortcut,
        },
        regions: ['page', 'editable'],
        modals: [],
        resolve() {
          const parentId = ctx.sidebarRight.mounted?.getSnapshot();
          return isCurrentParent(parentId)
            ? { status: 'handled', run: () => void openSideEntry(parentId).catch(() => {}) }
            : { status: 'pass' };
        },
      }), 'xlink-side-chat: shortcut');

      ctx.effect(() => ctx.slots.inject('conversation.chat.text-interaction', () =>
        // DSH's quote interaction claims the selection before later handlers are consulted.
        ctx.slots.register({ name: 'conversation.chat.text-interaction', key: 'quote', priority: -100, locale: 'messageQuotes' }, SelectionAction),
      ), 'xlink-side-chat: text interaction slot');

      ctx.effect(() => ctx.sidebarRightTabs.register({
        id: TAB_ID,
        kind: TAB_KIND,
        multiple: true,
        keepMounted: true,
        patterns: [`${TAB_RESOURCE_PREFIX}*`],
        canOpen: (address) => address === `${TAB_RESOURCE_PREFIX}legacy` || THREAD_ID.test(address.slice(TAB_RESOURCE_PREFIX.length)),
        title: () => '临时侧聊',
        guide: [
          {
            id: 'side-chat',
            order: 50,
            title: () => '临时侧聊',
            description: () => '在右侧用另一个模型临时提问，满意后再转为正式会话',
          },
        ],
      }), 'xlink-side-chat: right tab');

      ctx.effect(() => ctx.slots.inject('sidebar.right.pane.tab', () =>
        ctx.slots.register({
          name: 'sidebar.right.pane.tab',
          key: TAB_ID,
          children: {
            [TRANSCRIPT_SLOT]: { kind: 'single', scope: 'session' },
            [GEMINI_SETUP_SLOT]: { kind: 'single', scope: 'session' },
          },
        }, SideChatTabBody),
      ), 'xlink-side-chat: right tab body');
      ctx.effect(() => ctx.slots.inject('sidebar.right.pane.tab.title', () =>
        ctx.slots.register({ name: 'sidebar.right.pane.tab.title', key: TAB_ID }, SideChatTabTitle),
      ), 'xlink-side-chat: right tab title');
      ctx.effect(() => ctx.slots.inject(TRANSCRIPT_SLOT, () =>
        ctx.slots.register({ name: TRANSCRIPT_SLOT, locale: 'chat' }, NativeTranscript),
      ), 'xlink-side-chat: native transcript');
      ctx.effect(() => ctx.uiConversation?.userText?.register({
        id: SENT_QUOTES_NODE, order: -20, match: matchSentQuotes,
      }), 'xlink-side-chat: sent quotes rule');
      ctx.effect(() => ctx.slots.inject('conversation.user.text.node', () =>
        ctx.slots.register({ name: 'conversation.user.text.node', key: SENT_QUOTES_NODE }, NativeSentQuotes),
      ), 'xlink-side-chat: sent quotes');

      return {
        MAX_QUOTE_BYTES,
        MAX_TOTAL_QUOTES_BYTES,
        MAX_DRAFT_BYTES,
        MAX_QUOTE_COUNT,
        MAX_PROMPT_BYTES,
        validateQuoteAddition,
        extractTitle,
        extractPromoteTitle,
        isKnownPromoteFailure,
        parseEventsToMessages,
      };
    }

    return {
      inject: ['slots', 'sidebarRight', 'sidebarRightTabs', 'sessions', 'workspaces', 'inputTriggers', 'shortcuts', 'uiConversation', 'locale', 'remote'],
      apply,
      _test: {
        AssistantReply,
        MAX_QUOTE_BYTES,
        MAX_TOTAL_QUOTES_BYTES,
        MAX_DRAFT_BYTES,
        MAX_QUOTE_COUNT,
        MAX_PROMPT_BYTES,
        utf8Bytes,
        extractTitle,
        extractPromoteTitle,
        isKnownPromoteFailure,
        validateQuoteAddition,
        composePromptText,
        parseEventsToMessages,
        resolveRpcClient,
        readSideExecution,
        mergePendingLocalMessages,
      },
    };
  },
});
