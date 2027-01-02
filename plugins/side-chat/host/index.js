/**
 * dsh-xlink 侧边提问与会话转正 Host 底座插件。
 *
 * 零 `@deepseek-ai/*` 静态依赖：全部通过 Cordis `ctx` 服务访问内核能力。
 *
 * @module xlink-side-chat
 */
import { randomUUID } from 'node:crypto';
import { readFileSync, statSync } from 'node:fs';
import { MAX_SEND_BYTES, createSideChatRegistry, resolveRegistryPath } from './registry.js';
import { captureTextSurface, contextForModel, fitRenderedParentContext, LEGACY_PARENT_QUOTE_ID, PARENT_CONTEXT_SERVICE, previewParentState } from './context.js';
import { createFetchRouteHandler } from './rpc.js';

export const name = 'xlink-side-chat';
export const SIDE_CHAT_PRESET_ID = 'xlink-side-chat';
export const FETCH_ROUTE_PATH = '/api/xlink-side-chat';
const GEMINI_PROVIDER = 'xlink-antigravity-native';
const GEMINI_PROMPT_BYTES = 64 * 1024;
export const inject = ['connection'];

function readPluginVersion() {
  try {
    const pkg = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'));
    return typeof pkg?.version === 'string' && pkg.version ? pkg.version : 'unknown';
  } catch {
    return 'unknown';
  }
}

export const PLUGIN_VERSION = readPluginVersion();

function toRpcFailure(error, fallbackCode = 'gateway/internal') {
  if (error !== null && typeof error === 'object' && typeof error.code === 'string') {
    return {
      ok: false,
      error: {
        code: error.code,
        message: typeof error.message === 'string' ? error.message : String(error),
        details: error.details && typeof error.details === 'object' ? error.details : {},
      },
    };
  }
  return {
    ok: false,
    error: {
      code: fallbackCode,
      message: error instanceof Error ? error.message : String(error),
      details: {},
    },
  };
}

function badRequest(message, details = {}) {
  return {
    ok: false,
    error: { code: 'gateway/bad-request', message, details },
  };
}

function registryUnavailable() {
  return {
    ok: false,
    error: { code: 'gateway/internal', message: 'side-chat registry path unavailable (missing DSH_HOME)', details: {} },
  };
}

function normalizeModelPayload(modelObj) {
  if (modelObj === null || typeof modelObj !== 'object' || Array.isArray(modelObj)) {
    return null;
  }
  const provider = modelObj.provider;
  const model = modelObj.model;
  const reasoningEffort = modelObj.reasoningEffort;
  if (typeof provider !== 'string' || provider.trim() === '') return null;
  if (typeof model !== 'string' || model.trim() === '') return null;
  if (reasoningEffort !== undefined && (typeof reasoningEffort !== 'string' || reasoningEffort === '')) {
    return null;
  }
  return {
    provider,
    model,
    ...(reasoningEffort === undefined ? {} : { reasoningEffort }),
  };
}

function hasValidPromptContent(content) {
  if (!Array.isArray(content) || content.length === 0) return false;
  // 侧聊只接受纯文本，包括用户输入和侧聊中可见的引用快照。
  return content.every(
    (part) =>
      part !== null &&
      typeof part === 'object' &&
      part.type === 'text' &&
      typeof part.text === 'string' &&
      part.text.trim() !== '',
  );
}

async function readObservedEvents(sessionQuery, sessionId, options) {
  const observed = await sessionQuery.observeSession(sessionId, options);
  try {
    return observed?.events ?? [];
  } finally {
    if (typeof observed?.[Symbol.asyncDispose] === 'function') {
      await observed[Symbol.asyncDispose]();
    } else if (typeof observed?.[Symbol.dispose] === 'function') {
      observed[Symbol.dispose]();
    }
  }
}

async function inspectSessionHeader(ctx, sessionId) {
  const liveSession = ctx.get('sessions')?.get?.(sessionId);
  if (liveSession?.header) return liveSession.header;
  const sessionQuery = ctx.get('sessionQuery');
  if (sessionQuery) {
    if (typeof sessionQuery.listSessions === 'function') {
      const rows = await sessionQuery.listSessions();
      const hit = rows.find((row) => row?.header?.id === sessionId);
      if (hit?.header) return hit.header;
    }
    if (typeof sessionQuery.observeSession === 'function') {
      try {
        const observed = await sessionQuery.observeSession(sessionId);
        try {
          return observed?.header ?? null;
        } finally {
          if (typeof observed?.[Symbol.asyncDispose] === 'function') {
            await observed[Symbol.asyncDispose]();
          } else if (typeof observed?.[Symbol.dispose] === 'function') {
            observed[Symbol.dispose]();
          }
        }
      } catch (error) {
        if (error?.code === 'SESSION_QUERY_SESSION_NOT_FOUND') return null;
        throw error;
      }
    }
  }
  return null;
}

async function assertSideChatSession(
  ctx,
  sideSessionId,
  registry,
  { allowArchived = false, allowAlreadyPromotedSource = false } = {},
) {
  if (
    registry?.findByFormalId?.(sideSessionId) ||
    (!allowAlreadyPromotedSource && registry?.get?.(sideSessionId)?.status === 'formal')
  ) {
    return {
      ok: false,
      error: { code: 'side-chat/already-formal', message: '已转正的正式会话不可作为临时侧聊操作', details: { sideSessionId } },
    };
  }
  const header = await inspectSessionHeader(ctx, sideSessionId);
  if (!header) {
    return {
      ok: false,
      error: { code: 'session/not-found', message: `session "${sideSessionId}" not found`, details: { sessionId: sideSessionId } },
    };
  }
  if (header.isSeeded === true) {
    return {
      ok: false,
      error: { code: 'side-chat/already-formal', message: '已派生的正式会话不可作为临时侧聊操作', details: { sideSessionId } },
    };
  }
  if (header.origin !== 'side') {
    return {
      ok: false,
      error: {
        code: 'side-chat/not-side-chat',
        message: '目标会话不是 S2 侧聊会话（缺少 origin: side），拒绝操作',
        details: { sideSessionId, origin: header.origin ?? null },
      },
    };
  }
  if (header.agentPreset !== SIDE_CHAT_PRESET_ID) {
    return {
      ok: false,
      error: {
        code: 'side-chat/not-side-chat',
        message: '目标会话不是侧聊专用预设会话，拒绝操作',
        details: { sideSessionId, agentPreset: header.agentPreset ?? null },
      },
    };
  }
  const workspaceRegistry = ctx.get('workspaceRegistry');
  if (!allowArchived && workspaceRegistry?.archivedSessionIds?.includes?.(sideSessionId)) {
    return {
      ok: false,
      error: { code: 'side-chat/archived', message: '该临时侧聊已归档', details: { sideSessionId } },
    };
  }
  return { ok: true, header };
}

function isSessionRunning(ctx, sessionId) {
  return ctx.get('agents')?.get?.(sessionId)?.status === 'running';
}

function promptState(events, requestId) {
  const queues = { 'next-turn': [], 'next-step': [] };
  let open = false;
  let matched = false;
  let hasReply = false;
  let state;
  for (const { type, data } of events) {
    if (type === 'turn/start') {
      open = true;
      matched = false;
      hasReply = false;
    } else if (type === 'agent/inbox/spliced' && Object.hasOwn(queues, data.target)) {
      const removed = queues[data.target].splice(data.start, data.removedCount ?? 0,
        ...(data.inserted ?? []).map((message) => message.source?.rpcId));
      if (open && data.outcome !== 'canceled' && removed.includes(requestId)) matched = true;
    } else if (type === 'user/message' && data.source?.rpcId === requestId) {
      matched = true;
      state = { kind: 'admitted' };
    } else if (type === 'assistant/message' && matched && !data.interrupted && data.message) {
      hasReply = true;
    } else if (type === 'turn/end') {
      if (matched) {
        const completed = ['completed', 'max-tokens'].includes(data.reason?.kind);
        state = completed ? { kind: 'completed', hasReply } : { kind: 'failed' };
      }
      open = false;
      matched = false;
    }
  }
  return state ?? (matched || Object.values(queues).some((queue) => queue.includes(requestId))
    ? { kind: 'admitted' } : null);
}

async function readPromptState(ctx, sessionId, requestId) {
  const sessionQuery = ctx.get('sessionQuery');
  if (sessionQuery && typeof sessionQuery.observeSession === 'function') {
    try {
      const state = promptState(await readObservedEvents(sessionQuery, sessionId), requestId);
      if (state) return state;
    } catch (error) {
      if (error?.code !== 'SESSION_QUERY_SESSION_NOT_FOUND') throw error;
    }
  }
  const inbox = ctx.get('agents')?.get?.(sessionId)?.inbox;
  return [...(inbox?.nextTurn ?? []), ...(inbox?.nextStep ?? [])].some((msg) => msg?.source?.rpcId === requestId)
    ? { kind: 'admitted' } : null;
}

const THREAD_ID = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/u;
const THREAD_SESSION_PREFIX = 'session-xlink-side-';

function threadIdForSession(sessionId) {
  return sessionId.startsWith(THREAD_SESSION_PREFIX) ? sessionId.slice(THREAD_SESSION_PREFIX.length) : undefined;
}

function isLiveSideSessionRow(row, archivedSet) {
  const h = row?.header;
  if (!h?.id) return false;
  if (h.isSeeded === true) return false;
  if (h.origin !== 'side' || h.agentPreset !== SIDE_CHAT_PRESET_ID) return false;
  if (archivedSet.has(h.id)) return false;
  return true;
}

async function findLiveOrphanSideSession(ctx, registry, parentSessionId, allSessions, expectedSideId) {
  const workspaceRegistry = ctx.get('workspaceRegistry');
  const archivedSet = new Set(workspaceRegistry?.archivedSessionIds ?? []);
  const sessions = allSessions ?? (await ctx.get('sessionQuery')?.listSessions?.()) ?? [];
  const matches = sessions
    .filter((row) => {
      if (row?.header?.parentSession !== parentSessionId || !isLiveSideSessionRow(row, archivedSet)) return false;
      const id = row.header.id;
      if (expectedSideId ? id !== expectedSideId : threadIdForSession(id)) return false;
      const status = registry.get(id)?.status;
      return status !== 'formal' && status !== 'discarded';
    })
    .sort((a, b) => (b.header.createdAt ?? 0) - (a.header.createdAt ?? 0));
  return matches[0]?.header ?? null;
}

async function resolveSideChatCwd(ctx, { parentHeader, workspaceId, cwd }) {
  const workspaceRegistry = ctx.get('workspaceRegistry');
  const hasExplicitWorkspaceId = typeof workspaceId === 'string' && workspaceId.trim() !== '';
  const workspace = hasExplicitWorkspaceId
    ? workspaceRegistry?.get?.(workspaceId)
    : parentHeader?.id && workspaceRegistry?.list?.().find((ws) => Array.isArray(ws.sessionIds) && ws.sessionIds.includes(parentHeader.id));
  let rawCwd;
  if (workspace || hasExplicitWorkspaceId) {
    // 新内核与 session/create 一样使用默认环境的主目录，旧内核直接提供 path。
    if (workspace?.defaultEnvironmentId !== undefined) {
      try {
        rawCwd = workspaceRegistry.environments?.mainDirectory?.(workspace.defaultEnvironmentId);
      } catch (error) {
        if (error?.code !== 'ENVIRONMENT_UNKNOWN') throw error;
      }
    } else {
      rawCwd = workspace?.path;
    }
    if (!rawCwd) {
      const id = workspace?.id ?? workspaceId;
      const err = new Error(`workspace "${id}" not found or has no resolvable path`);
      err.code = 'side-chat/workspace-missing';
      err.details = { workspaceId: id };
      throw err;
    }
  } else if (typeof parentHeader?.cwd === 'string' && parentHeader.cwd.trim() !== '') {
    rawCwd = parentHeader.cwd;
  } else if (typeof cwd === 'string') {
    rawCwd = cwd.trim();
  }
  if (!rawCwd) {
    // 没有显式 workspace 也没有父 cwd：按 design §3.1 保留原生未归类状态，不猜 process.cwd()。
    return undefined;
  }
  const fsSvc = ctx.get('fs');
  const resolved = fsSvc && typeof fsSvc.resolve === 'function' ? await fsSvc.resolve(rawCwd) : rawCwd;
  const processed = fsSvc && typeof fsSvc.processPath === 'function' ? fsSvc.processPath(resolved) : resolved;
  if (!statSync(processed, { throwIfNoEntry: false })?.isDirectory()) {
    const err = new Error(`side-chat workspace directory not found: ${processed}`);
    err.code = 'side-chat/workspace-missing';
    err.details = { path: processed };
    throw err;
  }
  return processed;
}

async function createSideChatSession(ctx, { parentSessionId, workspaceId, cwd, model, sideSessionId = `session-${randomUUID()}` }) {
  const parentHeader = await inspectSessionHeader(ctx, parentSessionId);
  if (parentHeader?.origin === 'side') {
    const err = new Error('side-chat session cannot be the parent of another side-chat');
    err.code = 'side-chat/invalid-parent';
    err.details = { parentSessionId };
    throw err;
  }
  if (!parentHeader && (ctx.get('sessionQuery') || ctx.get('sessions'))) {
    const err = new Error(`parent session "${parentSessionId}" not found`);
    err.code = 'session/not-found';
    err.details = { sessionId: parentSessionId };
    throw err;
  }
  const agents = ctx.get('agents');
  const agentPresets = ctx.get('agentPresets');
  if (!agents || typeof agents.create !== 'function' || !agentPresets || typeof agentPresets.mount !== 'function') {
    const err = new Error('agents or agentPresets service unavailable for S2 side-chat creation');
    err.code = 'gateway/internal';
    err.details = {};
    throw err;
  }
  if (typeof agentPresets.resolve === 'function') {
    await agentPresets.resolve(SIDE_CHAT_PRESET_ID);
  }
  const canonicalCwd = await resolveSideChatCwd(ctx, { parentHeader, workspaceId, cwd });
  const defaultModelSvc = ctx.get('agentDefaultModel');
  const agentOptions = model
    ? {
        provider: model.provider,
        model: model.model,
        ...(model.reasoningEffort === undefined ? {} : { reasoningEffort: model.reasoningEffort }),
      }
    : defaultModelSvc && typeof defaultModelSvc.currentSelection === 'function'
      ? {
          get provider() { return defaultModelSvc.currentSelection()?.provider; },
          get model() { return defaultModelSvc.currentSelection()?.model; },
          get reasoningEffort() { return defaultModelSvc.currentSelection()?.reasoningEffort; },
        }
      : {};
  await agents.create({
    sessionId: sideSessionId,
    agentOptions,
    meta: {
      ...(canonicalCwd ? { cwd: canonicalCwd } : {}),
      origin: 'side',
      parentSession: parentSessionId,
      agentPreset: SIDE_CHAT_PRESET_ID,
    },
    setup: async (agentCtx) => {
      await agentPresets.mount(agentCtx, SIDE_CHAT_PRESET_ID);
    },
  });
  return { sideSessionId, parentHeader, canonicalCwd };
}

function findLastTurnEnd(events) {
  for (let idx = events.length - 1; idx >= 0; idx -= 1) {
    if (events[idx]?.type === 'turn/end') return events[idx];
  }
  return null;
}

/**
 * 装配侧聊 Host 底座服务。
 *
 * @param {object} ctx - 插件上下文。
 */
export function apply(ctx) {
  const sessionChains = new Map();
  const parentChains = new Map();

  const serialize = (map, key, task) => {
    const previous = map.get(key) ?? Promise.resolve();
    const run = previous.then(task, task);
    const tail = run.then(() => undefined, () => undefined);
    map.set(key, tail);
    return run.finally(() => {
      if (map.get(key) === tail) map.delete(key);
    });
  };

  const registryInstance = () => {
    const filePath = resolveRegistryPath(process.env);
    return filePath === null ? null : createSideChatRegistry({ filePath });
  };

  ctx.provide?.('xlinkSideChatModeAccess', (sessionId, task) =>
    serialize(sessionChains, sessionId, async () => {
      const registry = registryInstance();
      if (registry?.get(sessionId)?.status !== 'active') return null;
      const identity = await assertSideChatSession(ctx, sessionId, registry);
      return identity.ok ? task() : null;
    }));

  const pinnedContexts = new WeakMap();
  ctx.provide?.('xlinkSideChatSetupSession', async (parentSessionId, sessionId) => {
    if (!THREAD_ID.test(threadIdForSession(sessionId))) return null;
    const parentHeader = await inspectSessionHeader(ctx, parentSessionId);
    if (!parentHeader || parentHeader.origin === 'side' || registryInstance()?.get(sessionId)) return null;
    const cwd = await resolveSideChatCwd(ctx, { parentHeader });
    return { id: sessionId, header: { origin: 'side', cwd } };
  });
  ctx.provide?.('xlinkSideChatPromotionSource', (session) => {
    if (session.header.origin || !session.header.isSeeded) return undefined;
    const entry = registryInstance()?.findByFormalId(session.id);
    if (entry?.status === 'formal' && ctx.get('workspaceRegistry')?.archivedSessionIds?.includes(entry.sideSessionId)) {
      return entry.sideSessionId;
    }
  });
  ctx.provide?.('xlinkSideChatForkSource', async (session) => {
    const entry = registryInstance()?.get(session.id);
    if (entry?.status !== 'active' || !Number.isSafeInteger(entry.parentContextSeq)
      || isSessionRunning(ctx, entry.parentSessionId)) return undefined;
    const surface = await ctx.get('sessionQuery')?.readSurface(entry.parentSessionId).catch(() => null);
    if (!surface || surface.session?.origin === 'side' || surface.capturedThroughSeq !== entry.parentContextSeq
      || isSessionRunning(ctx, entry.parentSessionId)) return undefined;
    const messages = surface.events.filter(({ type }) => type === 'user/message' || type === 'assistant/message');
    if (messages.at(-1)?.type === 'assistant/message' && messages.every(({ type, data }) =>
      type !== 'assistant/message' || (!data?.interrupted && data?.message?.source?.provider === GEMINI_PROVIDER))) {
      return entry.parentSessionId;
    }
  });
  ctx.provide?.(PARENT_CONTEXT_SERVICE, (session, maxBytes) => {
    if (!pinnedContexts.has(session)) {
      pinnedContexts.set(session, registryInstance()?.get(session.header.id)?.parentContextText ?? null);
    }
    const text = pinnedContexts.get(session);
    return maxBytes === undefined ? text : fitRenderedParentContext(text, maxBytes);
  });

  const settlePrompt = (registry, entry, requestId, result) => {
    const { parentSessionId, threadId, sideSessionId } = entry;
    const draft = registry.getParentState(parentSessionId, threadId);
    if (draft?.pendingRequest?.requestId !== requestId) return;
    if (result?.kind === 'failed' || (result?.kind === 'completed' && !result.hasReply)) {
      const inbox = ctx.get('agents')?.get?.(sideSessionId)?.inbox;
      // The kernel may return a claim to the queue when the turn fails before step/start.
      for (const message of [...(inbox?.nextTurn ?? []), ...(inbox?.nextStep ?? [])]) {
        if (message.source?.rpcId === requestId) inbox.remove(message.id);
      }
      registry.setParentState(parentSessionId, { pendingRequest: null }, threadId);
    } else if (result?.kind === 'completed') {
      const quoted = draft.quotes.map(({ text }, index) => `[引用材料 ${index + 1}]\n${text}\n[/引用材料]`);
      const unchanged = [...quoted, draft.draft.trim()].filter(Boolean).join('\n\n') === draft.pendingRequest.text;
      registry.upsert(sideSessionId, { parentContextCommitted: true }, {
        parentState: {
          ...(unchanged ? { draft: '', quotes: [], selectedModel: null } : {}),
          pendingRequest: null, promotedFormalId: null, promotedTitle: '', parentContext: null,
        },
      });
    }
  };

  ctx.on?.('session/event', (session, event) => {
    if (session.header.origin !== 'side' || event.type !== 'turn/end') return;
    const registry = registryInstance();
    const entry = registry?.get(session.id);
    if (entry?.status !== 'active') return;
    const requestId = registry.getParentState(entry.parentSessionId, entry.threadId)?.pendingRequest?.requestId;
    if (requestId) settlePrompt(registry, entry, requestId, promptState(session.snapshotEvents(), requestId));
  });

  const verifyAndSelectOnAgent = async (sessionId, selected, registry, afterSelect) => {
    const sessionController = ctx.get('sessionController');
    const llm = ctx.get('llm');
    if (!sessionController || !llm) {
      return {
        ok: false,
        error: { code: 'gateway/internal', message: 'sessionController or llm service unavailable', details: {} },
      };
    }
    try {
      const available = await llm.isModelInCatalog(selected.provider, selected.model);
      if (!available) {
        return {
          ok: false,
          error: {
            code: 'session/model-unavailable',
            message: 'Select an available model before sending a message.',
            details: { provider: selected.provider, model: selected.model },
          },
        };
      }
      await llm.resolveCallConfig(selected);
    } catch (error) {
      return toRpcFailure(error, 'session/model-unavailable');
    }

    const found = await sessionController.resolveAgent(sessionId);
    if (found && 'error' in found) {
      return toRpcFailure(found.error, 'session/not-found');
    }
    const agent = found?.agent;
    if (!agent) {
      return {
        ok: false,
        error: { code: 'session/not-found', message: `session "${sessionId}" not found`, details: { sessionId } },
      };
    }
    // 只写本会话的 model/selection 事件，绝不调用 agentDefaultModel.saveSelection。
    agent.model.select(selected);
    await afterSelect?.(agent);
    try {
      registry?.setLastModel(selected);
    } catch (err) {
      ctx.logger?.warn?.(`${name}: 记录侧聊上次所选模型失败：${String(err?.message ?? err)}`);
    }
    return { ok: true, value: { selected: { ...selected } } };
  };

  const handleSelectModel = async (payload) => {
    const sessionId = payload?.sessionId;
    if (typeof sessionId !== 'string' || sessionId.trim() === '') {
      return badRequest('sessionId must be a non-empty string');
    }
    const selected = normalizeModelPayload({
      provider: payload?.provider,
      model: payload?.model,
      reasoningEffort: payload?.reasoningEffort,
    });
    if (!selected) {
      return badRequest('provider and model must be non-empty strings (optional reasoningEffort must be non-empty)');
    }

    return serialize(sessionChains, sessionId, async () => {
      const registry = registryInstance();
      try {
        const identity = await assertSideChatSession(ctx, sessionId, registry);
        if (!identity.ok) return identity;
        if (registry?.get?.(sessionId)?.status === 'promoting') {
          return {
            ok: false,
            error: { code: 'side-chat/promoting', message: '侧聊正在转正中，禁止切换模型', details: { sideSessionId: sessionId } },
          };
        }
        return await verifyAndSelectOnAgent(sessionId, selected, registry);
      } catch (error) {
        return toRpcFailure(error, 'session/model-unavailable');
      }
    });
  };

  const handleGetForParent = async (payload) => {
    const { parentSessionId, threadId } = payload ?? {};
    if (typeof parentSessionId !== 'string' || parentSessionId.trim() === '') {
      return badRequest('parentSessionId must be a non-empty string');
    }
    if (threadId !== undefined && (typeof threadId !== 'string' || !THREAD_ID.test(threadId))) {
      return badRequest('invalid threadId');
    }
    const registry = registryInstance();
    if (!registry) return registryUnavailable();

    const sessionQuery = ctx.get('sessionQuery');
    const workspaceRegistry = ctx.get('workspaceRegistry');

    const expectedSideId = threadId ? `${THREAD_SESSION_PREFIX}${threadId}` : undefined;
    return serialize(parentChains, expectedSideId ?? parentSessionId, async () => {
      try {
        const allSessions = sessionQuery ? await sessionQuery.listSessions() : null;
        const stored = expectedSideId ? registry.get(expectedSideId) : registry.findActiveByParent(parentSessionId);
        if (stored && stored.parentSessionId !== parentSessionId) return badRequest('side chat belongs to a different parent');
        const archived = new Set(workspaceRegistry?.archivedSessionIds ?? []);
        const expectedRow = expectedSideId && allSessions?.find((row) => row?.header?.id === expectedSideId);
        let closed = Boolean((threadId && stored && !['active', 'promoting'].includes(stored.status))
          || (!stored && expectedRow && !isLiveSideSessionRow(expectedRow, archived)));
        if (expectedRow && expectedRow.header.parentSession !== parentSessionId) return badRequest('side chat belongs to a different parent');
        let entry = closed ? null : stored;
        // 转正中优先保留恢复入口；即使侧聊已归档/暂时不可列出，也不能在这里降级成 archived/missing。
        if (entry && entry.status !== 'promoting') {
          if (archived.has(entry.sideSessionId)) {
            registry.upsert(entry.sideSessionId, { status: 'archived' });
            entry = null;
            closed = Boolean(threadId);
          } else if (allSessions && !allSessions.some((row) => row?.header?.id === entry.sideSessionId)) {
            registry.upsert(entry.sideSessionId, { status: 'missing' });
            entry = null;
            closed = Boolean(threadId);
          }
        }
        if (!closed && !entry && allSessions) {
          const orphan = await findLiveOrphanSideSession(ctx, registry, parentSessionId, allSessions, expectedSideId);
          if (orphan) {
            entry = registry.upsert(orphan.id, {
              parentSessionId,
              status: 'active',
              ...(threadId ? { threadId } : {}),
            });
          }
        }
        let parentState = registry.getParentState(parentSessionId, threadId);
        const pendingId = parentState?.pendingRequest?.requestId;
        if (entry?.status === 'active' && pendingId && !isSessionRunning(ctx, entry.sideSessionId)) {
          settlePrompt(registry, entry, pendingId, await readPromptState(ctx, entry.sideSessionId, pendingId));
          parentState = registry.getParentState(parentSessionId, threadId);
          entry = registry.get(entry.sideSessionId);
        }
        let contextError;
        const unsent = !entry || (entry.permissionsPrepared && !entry.parentContextCommitted);
        if (payload.includeParentContext === true && !closed && unsent && parentState?.parentContext === undefined) {
          try {
            const legacy = parentState?.quotes.find((quote) => quote.id === LEGACY_PARENT_QUOTE_ID);
            const explicit = parentState?.quotes.filter((quote) => quote.id !== LEGACY_PARENT_QUOTE_ID) ?? [];
            let snapshot = null;
            if (explicit.length === 0) {
              if (legacy) {
                snapshot = { turns: [legacy.text], summary: '', capturedThroughSeq: null, truncated: true };
              } else {
                const surface = await sessionQuery.readSurface(parentSessionId);
                if (surface.session?.origin === 'side') return badRequest('a side chat cannot provide parent context');
                snapshot = captureTextSurface(surface);
              }
            }
            parentState = registry.getParentState(parentSessionId, threadId);
            if (parentState?.parentContext === undefined) {
              const quotes = parentState?.quotes.filter((quote) => quote.id !== LEGACY_PARENT_QUOTE_ID) ?? [];
              parentState = registry.setParentState(parentSessionId, {
                quotes, parentContext: quotes.length ? null : snapshot,
              }, threadId);
            }
          } catch (error) {
            contextError = String(error?.message ?? error);
          }
        }
        // The native permission slot needs a real session, even before its first prompt.
        if (payload.preparePermissions === true && !closed && !entry) {
          if (typeof ctx.get('permissionPresets')?.set !== 'function') {
            return badRequest('当前内核不支持会话权限设置。');
          }
          const { workspaceId, cwd } = payload;
          const created = await createSideChatSession(ctx, {
            parentSessionId, workspaceId, cwd, sideSessionId: expectedSideId,
            model: parentState?.selectedModel,
          });
          entry = registry.upsert(created.sideSessionId, {
            parentSessionId, threadId, workspaceId, status: 'active', permissionsPrepared: true,
          });
        }
        if (entry?.status === 'active' && entry.permissionsPrepared && !entry.parentContextCommitted && parentState?.selectedModel) {
          const { agent } = await ctx.get('sessionController').resolveAgent(entry.sideSessionId);
          // Agent options set the route but do not publish the modelSelection projection for a blank side chat.
          if (agent && !agent.session.snapshotEvents().some(({ type }) => type === 'model/selection')) {
            agent.model.select(parentState.selectedModel);
          }
        }
        return { ok: true, value: {
          active: entry && { ...entry, parentContextText: undefined }, closed, lastModel: registry.getLastModel(),
          parentState: previewParentState(parentState), ...(contextError ? { contextError } : {}),
        } };
      } catch (error) {
        return toRpcFailure(error, 'gateway/internal');
      }
    });
  };

  const handleSaveDraft = (payload) => {
    const { parentSessionId, threadId } = payload ?? {};
    if (typeof parentSessionId !== 'string' || parentSessionId.trim() === '') {
      return badRequest('parentSessionId must be a non-empty string');
    }
    if (threadId !== undefined && (typeof threadId !== 'string' || !THREAD_ID.test(threadId))) {
      return badRequest('invalid threadId');
    }
    const registry = registryInstance();
    if (!registry) return registryUnavailable();

    const patch = {};
    if (payload?.clearPromotedBanner === true) {
      patch.promotedFormalId = null;
      patch.promotedTitle = '';
    }
    if ('draft' in (payload ?? {}) && payload.draft !== undefined) {
      patch.draft = payload.draft;
    }
    if ('quotes' in (payload ?? {}) && payload.quotes !== undefined) {
      patch.quotes = payload.quotes;
    }
    if (payload?.dropParentContext === true) patch.parentContext = null;
    if ('pendingRequest' in (payload ?? {}) && payload.pendingRequest !== undefined) {
      patch.pendingRequest = payload.pendingRequest;
    }
    if ('selectedModel' in (payload ?? {})) {
      const selection = normalizeModelPayload(payload.selectedModel);
      if (!selection && payload.selectedModel !== null) return badRequest('invalid draft model selection');
      patch.selectedModel = selection;
    }
    try {
      const parentState = registry.setParentState(parentSessionId, patch, threadId);
      return { ok: true, value: { parentState: previewParentState(parentState) } };
    } catch (error) {
      return badRequest(error instanceof Error ? error.message : String(error));
    }
  };

  const handleListForParent = async (payload) => {
    const parentSessionId = payload?.parentSessionId;
    if (typeof parentSessionId !== 'string' || parentSessionId.trim() === '') {
      return badRequest('parentSessionId must be a non-empty string');
    }
    const registry = registryInstance();
    if (!registry) return registryUnavailable();
    try {
      const sessions = await ctx.get('sessionQuery')?.listSessions?.();
      const archived = new Set(ctx.get('workspaceRegistry')?.archivedSessionIds ?? []);
      const data = registry.load();
      const live = new Set(sessions?.filter((row) => isLiveSideSessionRow(row, archived)).map((row) => row.header.id));
      const threads = new Map();
      const add = (threadId, title, updatedAt) => {
        if (!threadId || THREAD_ID.test(threadId)) {
          threads.set(threadId ?? null, { threadId: threadId ?? null, title, updatedAt });
        }
      };
      const drafts = [[undefined, data.parentStates[parentSessionId]], ...Object.entries(data.threadStates[parentSessionId] ?? {})];
      for (const [threadId, draft] of drafts) {
        if (draft?.draft || draft?.quotes?.length || draft?.pendingRequest || draft?.selectedModel || draft?.parentContext) {
          add(threadId, String(draft.draft ?? '').trim().split(/\r?\n/u)[0].slice(0, 48) || '未发送的侧聊', draft.updatedAt);
        }
      }
      for (const row of sessions ?? []) {
        const id = row?.header?.id;
        if (!live.has(id) || row.header.parentSession !== parentSessionId || data.entries[id]) continue;
        const threadId = threadIdForSession(id);
        if (!threads.has(threadId ?? null)) add(threadId, '临时侧聊', row.header.createdAt);
      }
      for (const entry of Object.values(data.entries)) {
        if (!entry || entry.parentSessionId !== parentSessionId) continue;
        if (entry.status === 'promoting' || (entry.status === 'active' && (!sessions || live.has(entry.sideSessionId)))) {
          add(entry.threadId, entry.title?.replace(/^临时侧聊：/u, '') || '临时侧聊', entry.updatedAt);
        } else if (entry.threadId) {
          threads.delete(entry.threadId);
        }
      }
      return { ok: true, value: { threads: [...threads.values()].sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0)) } };
    } catch (error) {
      return toRpcFailure(error, 'gateway/internal');
    }
  };

  const handleBindParent = async (payload) => {
    const parentSessionId = payload?.parentSessionId;
    const sideSessionId = payload?.sideSessionId;
    if (typeof parentSessionId !== 'string' || parentSessionId.trim() === '') {
      return badRequest('parentSessionId must be a non-empty string');
    }
    if (typeof sideSessionId !== 'string' || sideSessionId.trim() === '') {
      return badRequest('sideSessionId must be a non-empty string');
    }
    if (parentSessionId === sideSessionId) {
      return badRequest('parentSessionId and sideSessionId cannot be equal');
    }
    if (threadIdForSession(sideSessionId)) return badRequest('this side chat is bound to its own thread');

    return serialize(parentChains, parentSessionId, async () => {
      const registry = registryInstance();
      if (!registry) return registryUnavailable();

      try {
        if (registry.get(sideSessionId)?.status === 'promoting') {
          return {
            ok: false,
            error: { code: 'side-chat/promoting', message: '侧聊正在转正中，禁止重新绑定', details: { sideSessionId } },
          };
        }
        const existingActive = registry.findActiveByParent(parentSessionId);
        if (existingActive?.status === 'promoting') {
          return {
            ok: false,
            error: {
              code: 'side-chat/promoting',
              message: '当前父会话的侧聊正在转正中，请先完成转正恢复',
              details: { parentSessionId, sideSessionId: existingActive.sideSessionId },
            },
          };
        }
        const identity = await assertSideChatSession(ctx, sideSessionId, registry);
        if (!identity.ok) return identity;
        if (identity.header.parentSession && identity.header.parentSession !== parentSessionId) {
          return {
            ok: false,
            error: {
              code: 'side-chat/parent-mismatch',
              message: '侧聊会话已绑定其他父会话',
              details: { parentSessionId, recordedParent: identity.header.parentSession, sideSessionId },
            },
          };
        }
        if (existingActive && existingActive.sideSessionId !== sideSessionId) {
          const archivedSet = new Set(ctx.get('workspaceRegistry')?.archivedSessionIds ?? []);
          const allSessions = await ctx.get('sessionQuery')?.listSessions?.();
          const stillAlive =
            !archivedSet.has(existingActive.sideSessionId) &&
            (!allSessions || allSessions.some((row) => row?.header?.id === existingActive.sideSessionId));
          if (stillAlive) {
            return {
              ok: false,
              error: {
                code: 'side-chat/active-exists',
                message: '当前父会话已存在未结束的侧聊',
                details: { parentSessionId, activeSideSessionId: existingActive.sideSessionId },
              },
            };
          }
        }

        const patch = {
          parentSessionId,
          status: 'active',
        };
        if (typeof payload?.workspaceId === 'string') patch.workspaceId = payload.workspaceId;
        if (typeof payload?.title === 'string') patch.title = payload.title;

        const draftPatch = {};
        if ('draft' in (payload ?? {}) && payload.draft !== undefined) draftPatch.draft = payload.draft;
        if ('quotes' in (payload ?? {}) && payload.quotes !== undefined) draftPatch.quotes = payload.quotes;
        if ('pendingRequest' in (payload ?? {}) && payload.pendingRequest !== undefined) {
          draftPatch.pendingRequest = payload.pendingRequest;
        }
        if (Object.keys(draftPatch).length > 0) {
          try {
            registry.setParentState(parentSessionId, draftPatch);
          } catch (err) {
            return badRequest(err instanceof Error ? err.message : String(err));
          }
        }

        const entry = registry.upsert(sideSessionId, patch);
        const normalizedLastModel = normalizeModelPayload(payload?.lastModel);
        if (normalizedLastModel) {
          registry.setLastModel(normalizedLastModel);
        }
        return { ok: true, value: { entry } };
      } catch (error) {
        return toRpcFailure(error, 'gateway/internal');
      }
    });
  };

  const handleSend = async (payload) => {
    const parentSessionId = payload?.parentSessionId;
    const threadId = payload?.threadId;
    const requestedSideId = payload?.sideSessionId;
    const requestId = payload?.requestId;
    const workspaceId = typeof payload?.workspaceId === 'string' ? payload.workspaceId : undefined;
    const cwd = typeof payload?.cwd === 'string' ? payload.cwd : undefined;
    const rawTitle = typeof payload?.title === 'string' ? payload.title.trim() : '';
    const selected = normalizeModelPayload(payload?.model);

    if (typeof parentSessionId !== 'string' || parentSessionId.trim() === '') {
      return badRequest('parentSessionId must be a non-empty string');
    }
    if (threadId !== undefined && (typeof threadId !== 'string' || !THREAD_ID.test(threadId))) {
      return badRequest('invalid threadId');
    }
    if (requestedSideId !== undefined && (typeof requestedSideId !== 'string' || requestedSideId.trim() === '')) {
      return badRequest('sideSessionId must be a non-empty string');
    }
    if (requestedSideId === parentSessionId) {
      return badRequest('parentSessionId and sideSessionId cannot be equal');
    }
    if (requestedSideId && threadIdForSession(requestedSideId) !== threadId) {
      return badRequest('sideSessionId does not belong to this thread');
    }
    if (typeof requestId !== 'string' || requestId.trim() === '') {
      return badRequest('requestId must be a non-empty string');
    }
    if (!hasValidPromptContent(payload?.content)) {
      return badRequest('content must contain non-whitespace text');
    }
    if (!selected) {
      return badRequest('model must specify non-empty provider and model');
    }
    const contentBytes = payload.content.reduce(
      (sum, part) => sum + (part?.type === 'text' && typeof part.text === 'string' ? Buffer.byteLength(part.text, 'utf8') : 0),
      0,
    );
    if (contentBytes > MAX_SEND_BYTES) {
      return {
        ok: false,
        error: {
          code: 'side-chat/content-too-large',
          message: `发送内容超过 ${MAX_SEND_BYTES} 字节 UTF-8 上限`,
          details: { bytes: contentBytes, maxBytes: MAX_SEND_BYTES },
        },
      };
    }

    const registry = registryInstance();
    if (!registry) return registryUnavailable();
    const sessionController = ctx.get('sessionController');
    const llm = ctx.get('llm');
    if (!sessionController || !llm) {
      return {
        ok: false,
        error: { code: 'gateway/internal', message: 'sessionController or llm service unavailable', details: {} },
      };
    }

    // 发前校验模型目录与调用配置，避免无效模型触发创建空白侧聊。
    let callConfig;
    try {
      const available = await llm.isModelInCatalog(selected.provider, selected.model);
      if (!available) {
        return {
          ok: false,
          error: {
            code: 'session/model-unavailable',
            message: 'Select an available model before sending a message.',
            details: { provider: selected.provider, model: selected.model },
          },
        };
      }
      callConfig = await llm.resolveCallConfig(selected);
    } catch (error) {
      return toRpcFailure(error, 'session/model-unavailable');
    }

    const sideTitle = rawTitle ? (rawTitle.startsWith('临时侧聊：') ? rawTitle : `临时侧聊：${rawTitle}`) : '临时侧聊';

    // UUID 先于首发确定，两个窗口重试可以找回同一条侧聊。
    const expectedSideId = threadId ? `${THREAD_SESSION_PREFIX}${threadId}` : undefined;
    let resolvedSideId;
    try {
      const prepResult = await serialize(parentChains, expectedSideId ?? parentSessionId, async () => {
        if (requestedSideId) {
          const existingReg = registry.get(requestedSideId);
          if (existingReg?.status === 'promoting') {
            return {
              ok: false,
              error: {
                code: 'side-chat/promoting',
                message: '该侧聊正在转正中，请先完成转正恢复',
                details: { parentSessionId, sideSessionId: requestedSideId },
              },
            };
          }
          return { ok: true, sideSessionId: requestedSideId };
        }

        const workspaceRegistry = ctx.get('workspaceRegistry');
        const archivedSet = new Set(workspaceRegistry?.archivedSessionIds ?? []);
        const allSessions = await ctx.get('sessionQuery')?.listSessions?.();
        let activeEntry = expectedSideId ? registry.get(expectedSideId) : registry.findActiveByParent(parentSessionId);
        const expectedRow = expectedSideId && allSessions?.find((row) => row?.header?.id === expectedSideId);
        if (expectedSideId) {
          if ((activeEntry && activeEntry.parentSessionId !== parentSessionId)
            || (expectedRow && (expectedRow.header.parentSession !== parentSessionId || !isLiveSideSessionRow(expectedRow, archivedSet)))) {
            return badRequest('side chat is closed or belongs to a different parent');
          }
          if (activeEntry && !['active', 'promoting'].includes(activeEntry.status)) return badRequest('side chat is closed');
        }
        if (activeEntry && activeEntry.status !== 'promoting') {
          const isArchived = archivedSet.has(activeEntry.sideSessionId);
          const existsInList = !allSessions || allSessions.some((row) => row?.header?.id === activeEntry.sideSessionId);
          if (isArchived || !existsInList) {
            registry.upsert(activeEntry.sideSessionId, { status: isArchived ? 'archived' : 'missing' });
            if (threadId) return badRequest('side chat is closed');
            activeEntry = null;
          }
        }
        if (!activeEntry && allSessions) {
          const orphan = await findLiveOrphanSideSession(ctx, registry, parentSessionId, allSessions, expectedSideId);
          if (orphan) {
            activeEntry = registry.upsert(orphan.id, { parentSessionId, status: 'active', ...(threadId ? { threadId } : {}) });
          }
        }
        if (activeEntry) {
          if (activeEntry.status === 'promoting') {
            return {
              ok: false,
              error: {
                code: 'side-chat/promoting',
                message: '当前父会话的侧聊正在转正中，请先完成转正恢复',
                details: { parentSessionId, sideSessionId: activeEntry.sideSessionId },
              },
            };
          }
          return { ok: true, sideSessionId: activeEntry.sideSessionId };
        }

        const created = await createSideChatSession(ctx, {
          parentSessionId, workspaceId, cwd, model: selected, sideSessionId: expectedSideId,
        });
        await sessionController.rename({ sessionId: created.sideSessionId, title: sideTitle });
        registry.upsert(created.sideSessionId, {
          parentSessionId,
          ...(threadId ? { threadId } : {}),
          status: 'active',
          hasRenamed: true,
          ...(workspaceId ? { workspaceId } : {}),
          title: sideTitle,
        });
        return { ok: true, sideSessionId: created.sideSessionId };
      });
      if (!prepResult.ok) return prepResult;
      resolvedSideId = prepResult.sideSessionId;
    } catch (error) {
      return toRpcFailure(error, 'gateway/internal');
    }

    // 再在同一 sideSessionId 队列内串行完成：身份校验 -> 幂等回查 -> selectModel -> prompt。
    return serialize(sessionChains, resolvedSideId, async () => {
      try {
        const identity = await assertSideChatSession(ctx, resolvedSideId, registry);
        if (!identity.ok) return identity;
        const regEntry = registry.get(resolvedSideId);
        const boundParent = regEntry?.parentSessionId ?? identity.header.parentSession;
        if (boundParent && boundParent !== parentSessionId) {
          return {
            ok: false,
            error: {
              code: 'side-chat/parent-mismatch',
              message: '侧聊会话与当前主会话不匹配',
              details: { parentSessionId, boundParent, sideSessionId: resolvedSideId },
            },
          };
        }
        if (regEntry?.status === 'promoting') {
          return {
            ok: false,
            error: {
              code: 'side-chat/promoting',
              message: '该侧聊正在转正中，禁止继续发送',
              details: { parentSessionId, sideSessionId: resolvedSideId },
            },
          };
        }

        const requestState = await readPromptState(ctx, resolvedSideId, requestId);
        if (requestState?.kind === 'failed'
          || (selected.provider === GEMINI_PROVIDER && requestState?.kind === 'completed' && !requestState.hasReply)) {
          if (regEntry) settlePrompt(registry, regEntry, requestId, requestState);
          return {
            ok: false,
            error: {
              code: 'side-chat/request-failed',
              message: '上一轮未完成，已保留草稿，请重新发送。',
              details: { sideSessionId: resolvedSideId },
            },
          };
        }
        const draft = registry.getParentState(parentSessionId, threadId);
        const keepDraft = selected.provider === GEMINI_PROVIDER && draft?.pendingRequest?.requestId === requestId;
        if (requestState) {
          const settlement = selected.provider === GEMINI_PROVIDER ? requestState
            : { kind: 'completed', hasReply: true };
          if (regEntry) settlePrompt(registry, regEntry, requestId, settlement);
          return {
            ok: true,
            value: {
              sideSessionId: resolvedSideId,
              selected: { ...selected },
              accepted: true,
              alreadyAdmitted: true,
              ...(selected.provider === GEMINI_PROVIDER ? { keepDraft: true } : {}),
              parentContextUsed: regEntry?.parentContextUsed ?? null,
            },
          };
        }

        let context;
        const draftContext = !regEntry?.parentContextCommitted && !draft?.quotes.length && draft?.parentContext;
        if (draftContext) {
          const modelInfo = await llm.resolveModelInfo?.(selected.provider, selected.model);
          const maxContextBytes = selected.provider === GEMINI_PROVIDER ? GEMINI_PROMPT_BYTES - contentBytes - 2 : undefined;
          context = contextForModel(draftContext, modelInfo?.context?.contextWindow, contentBytes, callConfig?.maxTokens, maxContextBytes);
          if (!context && maxContextBytes === undefined) return badRequest('当前模型的上下文空间不足，请移除引用或缩短问题后重试。');
        }
        const contextUsed = context ? { turns: context.turns, summary: context.summary, truncated: context.truncated }
          : draftContext ? { turns: 0, summary: false, truncated: true } : null;
        const selRes = await verifyAndSelectOnAgent(resolvedSideId, selected, registry, async (agent) => {
          if (selected.provider === GEMINI_PROVIDER) {
            try {
              const ready = ctx.get('xlinkAntigravitySideChatReady');
              if (!ready) throw new Error('Gemini 连接检查不可用，请重新加载模型。');
              await ready(agent);
            } catch (error) {
              throw Object.assign(new Error(error.message), {
                code: error.bridgeCode ?? 'gateway/internal', details: { sideSessionId: resolvedSideId },
              });
            }
          }
          if (regEntry?.parentContextCommitted || (!draftContext && !regEntry?.parentContextText)) return;
          if (context && typeof agent.ctx?.systemPrompt?.context !== 'function') {
            throw new Error('当前内核无法承载独立的主会话上下文，请移除上下文后重试。');
          }
          const text = context?.text ?? null;
          registry.upsert(resolvedSideId, { parentSessionId, threadId, parentContextText: text,
            parentContextUsed: contextUsed, parentContextSeq: draftContext?.capturedThroughSeq ?? null });
          pinnedContexts.set(agent.session, text);
        });
        if (!selRes.ok) return selRes;

        if (!regEntry?.hasRenamed) {
          const existingEvents = ctx.get('sessionQuery')
            ? await readObservedEvents(ctx.get('sessionQuery'), resolvedSideId).catch(() => [])
            : [];
          if (!existingEvents.some((event) => event.type === 'user/message' && event.data.source?.kind === 'user')) {
            await sessionController.rename({ sessionId: resolvedSideId, title: sideTitle });
          }
        }

        await sessionController.prompt(
          {
            requestId,
            sessionId: resolvedSideId,
            mode: 'queue',
            content: payload.content,
          },
          new AbortController().signal,
        );

        registry.upsert(resolvedSideId, {
          parentSessionId,
          ...(threadId ? { threadId } : {}),
          status: 'active',
          hasRenamed: true,
          ...(!keepDraft ? { parentContextCommitted: true } : {}),
          ...(workspaceId ? { workspaceId } : {}),
          ...(!regEntry?.title ? { title: sideTitle } : {}),
        }, keepDraft ? undefined : {
          parentState: {
            draft: '',
            quotes: [],
            pendingRequest: null,
            selectedModel: null,
            promotedFormalId: null,
            promotedTitle: '',
            parentContext: null,
          },
        });

        return {
          ok: true,
          value: {
            sideSessionId: resolvedSideId,
            selected: selRes.value.selected,
            accepted: true,
            alreadyAdmitted: false,
            ...(keepDraft ? { keepDraft } : {}),
            parentContextUsed: contextUsed ?? regEntry?.parentContextUsed ?? null,
          },
        };
      } catch (error) {
        return toRpcFailure(error, 'gateway/internal');
      }
    });
  };

  const handleDiscard = async (payload) => {
    const sideSessionId = payload?.sideSessionId;
    if (typeof sideSessionId !== 'string' || sideSessionId.trim() === '') {
      return badRequest('sideSessionId must be a non-empty string');
    }
    return serialize(sessionChains, sideSessionId, async () => {
      const registry = registryInstance();
      const workspaceRegistry = ctx.get('workspaceRegistry');
      if (!registry || !workspaceRegistry) {
        return {
          ok: false,
          error: { code: 'gateway/internal', message: 'discard prerequisites unavailable (workspaceRegistry/registry)', details: {} },
        };
      }
      const existing = registry.get(sideSessionId);
      if (!existing) {
        return {
          ok: false,
          error: { code: 'side-chat/not-registered', message: '该会话不在侧聊登记表中，拒绝丢弃', details: { sideSessionId } },
        };
      }
      if (existing.status === 'formal') {
        return {
          ok: false,
          error: { code: 'side-chat/already-formal', message: '已转正的正式会话不可作为临时侧聊丢弃', details: { sideSessionId } },
        };
      }
      if (existing.status === 'promoting') {
        return {
          ok: false,
          error: { code: 'side-chat/promoting', message: '侧聊正在转正中，请先完成或重试转正', details: { sideSessionId } },
        };
      }
      try {
        const identity = await assertSideChatSession(ctx, sideSessionId, registry, { allowArchived: true });
        if (!identity.ok) return identity;
        await workspaceRegistry.archiveSession(sideSessionId, { stopActivity: true });
        registry.upsert(sideSessionId, { status: 'discarded', parentContextText: null });
        if (existing.parentSessionId) {
          registry.setParentState(existing.parentSessionId, {
            draft: '',
            quotes: [],
            pendingRequest: null,
            selectedModel: null,
            promotedFormalId: null,
            promotedTitle: '',
            parentContext: null,
          }, existing.threadId);
        }
        return { ok: true, value: { discarded: true } };
      } catch (error) {
        return toRpcFailure(error, 'gateway/internal');
      }
    });
  };

  const handlePromote = async (payload) => {
    const sideSessionId = payload?.sideSessionId;
    const rawTitle = payload?.title;
    if (typeof sideSessionId !== 'string' || sideSessionId.trim() === '') {
      return badRequest('sideSessionId must be a non-empty string');
    }
    if (rawTitle !== undefined && typeof rawTitle !== 'string') {
      return badRequest('title must be a string');
    }
    const title = typeof rawTitle === 'string' ? rawTitle.trim() : '';

    return serialize(sessionChains, sideSessionId, async () => {
      const sessionController = ctx.get('sessionController');
      const sessionQuery = ctx.get('sessionQuery');
      const workspaceRegistry = ctx.get('workspaceRegistry');
      const registry = registryInstance();
      if (!sessionController || !sessionQuery || !workspaceRegistry || !registry) {
        return {
          ok: false,
          error: {
            code: 'gateway/internal',
            message: 'promote prerequisites unavailable (sessionController/sessionQuery/workspaceRegistry/registry)',
            details: {},
          },
        };
      }

      try {
        const identity = await assertSideChatSession(ctx, sideSessionId, registry, {
          allowArchived: true,
          allowAlreadyPromotedSource: true,
        });
        if (!identity.ok) return identity;
        const sideHeader = identity.header;
        const existing = registry.get(sideSessionId);
        if (existing?.status === 'discarded') {
          return {
            ok: false,
            error: { code: 'side-chat/discarded', message: '已丢弃的侧聊不可再转正', details: { sideSessionId } },
          };
        }
        const parentId = existing?.parentSessionId ?? sideHeader.parentSession;
        const threadId = existing?.threadId ?? threadIdForSession(sideSessionId);
        const allSessions = await sessionQuery.listSessions();
        const sourceArchived = () => workspaceRegistry.archivedSessionIds?.includes(sideSessionId) === true;

        const finishFormal = async (formalSessionId, reused, promotionModel = existing?.promotionModel) => {
          if (!sourceArchived()) {
            if (promotionModel) {
              const found = await sessionController.resolveAgent(formalSessionId);
              if (!found?.agent) throw found?.error ?? new Error('无法恢复转正会话的模型选择');
              found.agent.model.select(promotionModel);
            }
            if (title !== '') {
              await sessionController.rename({ sessionId: formalSessionId, title });
            }
            await workspaceRegistry.archiveSession(sideSessionId);
          }
          registry.upsert(sideSessionId, {
            ...(parentId ? { parentSessionId: parentId } : {}),
            ...(threadId ? { threadId } : {}),
            formalSessionId,
            status: 'formal',
            parentContextText: null,
            ...(title !== '' ? { title } : {}),
          }, {
            parentState: parentId && {
              draft: '',
              quotes: [],
              pendingRequest: null,
              selectedModel: null,
              promotedFormalId: formalSessionId,
              promotedTitle: title || existing?.title || '正式会话',
            },
          });
          return { ok: true, value: { formalSessionId, reused } };
        };

        const reuseFork = async (formalSessionId) => {
          if (sourceArchived()) {
            // 登记表丢失时，归档说明改名和选模已完成。恢复映射即可。
            registry.upsert(sideSessionId, { parentSessionId: parentId, formalSessionId, status: 'formal', ...(threadId ? { threadId } : {}) });
            return { ok: true, value: { formalSessionId, reused: true, alreadyFormal: true } };
          }
          registry.upsert(sideSessionId, { parentSessionId: parentId, formalSessionId, status: 'promoting', ...(threadId ? { threadId } : {}) });
          return await finishFormal(formalSessionId, true);
        };

        // 1. 优先命中登记表已记录的 formalSessionId；已记录但当前不可访问时不得再次 fork 出第二条正式记录。
        if (existing?.formalSessionId) {
          if (allSessions.some((row) => row?.header?.id === existing.formalSessionId)) {
            if (existing.status === 'formal') {
              return { ok: true, value: { formalSessionId: existing.formalSessionId, reused: true, alreadyFormal: true } };
            }
            return await finishFormal(existing.formalSessionId, true);
          }
          return {
            ok: false,
            error: {
              code: 'side-chat/formal-missing',
              message: '登记表记录的正式会话当前不可访问，请重试或检查工作区',
              details: { sideSessionId, formalSessionId: existing.formalSessionId },
            },
          };
        }

        // 2. 读取侧聊事件并确定最近已完成的 turn/end 边界与已完成轮次内的用户消息 ID 集合。
        const sideEvents = await readObservedEvents(sessionQuery, sideSessionId);
        const lastTurnEnd = findLastTurnEnd(sideEvents);
        const boundarySeq = lastTurnEnd?.seq ?? Infinity;
        const completedUserIds = sideEvents
          .filter(
            (event) =>
              (event?.seq ?? Infinity) <= boundarySeq &&
              event?.type === 'user/message' &&
              event?.data?.id !== undefined &&
              (event?.data?.source === undefined || event?.data?.source?.kind === 'user'),
          )
          .map((event) => event.data.id);

        // 3. 登记表丢失或未落盘时回查：优先原生 parentSession 谱系，其次严格匹配 isSeeded + origin===undefined + preset + 已完成用户消息前缀。
        const directParentMatch = allSessions.find(
          (row) =>
            row?.header?.id &&
            row.header.id !== sideSessionId &&
            row.header.isSeeded === true &&
            row.header.origin === undefined &&
            row.header.agentPreset === SIDE_CHAT_PRESET_ID &&
            row.header.parentSession === sideSessionId,
        );
        if (directParentMatch) {
          return await reuseFork(directParentMatch.header.id);
        }

        if (completedUserIds.length > 0) {
          for (const row of allSessions) {
            const h = row?.header;
            const candidateId = h?.id;
            if (
              !candidateId ||
              candidateId === sideSessionId ||
              h?.isSeeded !== true ||
              h?.origin !== undefined ||
              h?.agentPreset !== SIDE_CHAT_PRESET_ID
            ) {
              continue;
            }
            if (sideHeader.cwd && h.cwd && h.cwd !== sideHeader.cwd) continue;
            const candidateEvents = await readObservedEvents(sessionQuery, candidateId);
            const candidateUserIds = candidateEvents
              .filter(
                (event) =>
                  event?.type === 'user/message' &&
                  event?.data?.id !== undefined &&
                  (event?.data?.source === undefined || event?.data?.source?.kind === 'user'),
              )
              .map((event) => event.data.id);
            // 正式会话转正后可能继续追加用户消息；只要求侧聊已完成用户消息是候选的前缀，拒绝顺序不一致的 fork。
            const prefixMatches = completedUserIds.every((id, index) => candidateUserIds[index] === id);
            if (prefixMatches) {
              return await reuseFork(candidateId);
            }
          }
        }

        // 4. 拒绝仍在生成中或尚无已完成轮次的会话转正；显式传递最近一次 turn/end 的 atSeq。
        if (sourceArchived()) {
          return {
            ok: false,
            error: { code: 'side-chat/archived', message: '该临时侧聊已归档', details: { sideSessionId } },
          };
        }
        if (isSessionRunning(ctx, sideSessionId)) {
          return {
            ok: false,
            error: {
              code: 'side-chat/session-running',
              message: '侧聊正在生成回复，请等待本轮完成或停止后再转为正式会话',
              details: { sideSessionId },
            },
          };
        }
        if (!lastTurnEnd) {
          return {
            ok: false,
            error: {
              code: 'session/fork-unavailable',
              message: '侧聊尚无已完成的回复轮次，无法转为正式会话',
              details: { sideSessionId },
            },
          };
        }

        // 截点之后的显式选模不在 fork 种子里，单独落盘以便转正中断后恢复。
        const promotionModel = existing?.promotionModel ?? normalizeModelPayload(sideEvents.findLast(
          (event) => event.seq > lastTurnEnd.seq && event.type === 'model/selection',
        )?.data);
        registry.upsert(sideSessionId, {
          ...(parentId ? { parentSessionId: parentId } : {}),
          status: 'promoting',
          promotionModel,
        });
        const forked = await sessionController.fork({ sessionId: sideSessionId, atSeq: lastTurnEnd.seq });
        const formalSessionId = forked.sessionId;
        registry.upsert(sideSessionId, {
          ...(parentId ? { parentSessionId: parentId } : {}),
          formalSessionId,
          status: 'promoting',
        });
        return await finishFormal(formalSessionId, false, promotionModel);
      } catch (error) {
        return toRpcFailure(error, 'gateway/internal');
      }
    });
  };

  const handleRegistry = (payload) => {
    const registry = registryInstance();
    if (!registry) {
      return {
        ok: false,
        error: { code: 'gateway/internal', message: 'side-chat registry path unavailable (missing DSH_HOME)', details: {} },
      };
    }
    const action = payload?.action;
    if (action === 'list') {
      const workspaceRegistry = ctx.get('workspaceRegistry');
      return {
        ok: true,
        value: {
          entries: registry.list(),
          lastModel: registry.getLastModel(),
          archivedSessionIds: workspaceRegistry ? [...workspaceRegistry.archivedSessionIds] : [],
        },
      };
    }
    if (action === 'clear') {
      if (process.env.DSH_XLINK_SIDE_CHAT_ALLOW_CLEAR !== '1') {
        return {
          ok: false,
          error: {
            code: 'side-chat/clear-disabled',
            message: '登记表清空仅用于探针/测试；生产环境未开放',
            details: {},
          },
        };
      }
      registry.clear();
      return { ok: true, value: { cleared: true } };
    }
    return badRequest(`unknown registry action: ${String(action ?? '')}`);
  };

  const dispatch = async (method, payload) => {
    switch (method) {
      case 'capabilities':
        return {
          ok: true,
          value: {
            pluginVersion: PLUGIN_VERSION,
            presetId: SIDE_CHAT_PRESET_ID,
            creationMode: 'origin-side',
            services: {
              agents: Boolean(ctx.get('agents')),
              agentPresets: Boolean(ctx.get('agentPresets')),
              agentDefaultModel: Boolean(ctx.get('agentDefaultModel')),
              sessionController: Boolean(ctx.get('sessionController')),
              llm: Boolean(ctx.get('llm')),
              sessionQuery: Boolean(ctx.get('sessionQuery')),
              workspaceRegistry: Boolean(ctx.get('workspaceRegistry')),
            },
          },
        };
      case 'selectModel':
        return await handleSelectModel(payload);
      case 'send':
        return await handleSend(payload);
      case 'getForParent':
        return await handleGetForParent(payload);
      case 'listForParent':
        return await handleListForParent(payload);
      case 'saveDraft':
        return handleSaveDraft(payload);
      case 'bindParent':
        return await handleBindParent(payload);
      case 'discard':
        return await handleDiscard(payload);
      case 'promote':
        return await handlePromote(payload);
      case 'registry':
        return handleRegistry(payload);
      default:
        return badRequest(`unknown method: ${method}`);
    }
  };

  const routeHandler = createFetchRouteHandler({ dispatch, logger: ctx.logger });
  ctx.effect(() => {
    const connection = ctx.connection;
    if (!connection || typeof connection.fetch?.register !== 'function') {
      ctx.logger?.warn?.(`${name}: connection.fetch.register 不可用，侧聊桥路由未注册`);
      return undefined;
    }
    return connection.fetch.register({
      kind: 'exact',
      path: FETCH_ROUTE_PATH,
      methods: ['POST'],
      requestBody: 'buffered',
      fetch: routeHandler,
    });
  }, `${name}: ${FETCH_ROUTE_PATH} exact fetch route`);
}
