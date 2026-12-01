/**
 * dsh-xlink 侧边提问与会话转正 Host 底座插件。
 *
 * 零 `@deepseek-ai/*` 静态依赖：全部通过 Cordis `ctx` 服务访问内核能力。
 *
 * @module xlink-side-chat
 */
import { readFileSync } from 'node:fs';
import { createSideChatRegistry, resolveRegistryPath } from './registry.js';
import { createFetchRouteHandler } from './rpc.js';

export const name = 'xlink-side-chat';
export const SIDE_CHAT_PRESET_ID = 'xlink-side-chat';
export const FETCH_ROUTE_PATH = '/api/xlink-side-chat';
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

/**
 * 判断一个 Agent 是否属于侧聊专用预设。
 *
 * @param {object} ctx - 插件根上下文。
 * @param {object} agent - 目标 Agent 实例。
 * @returns {boolean}
 */
export function isSideChatAgent(ctx, agent) {
  if (!agent) return false;
  try {
    const presets = ctx?.get?.('agentPresets');
    if (presets?.composedPreset?.(agent.ctx) === SIDE_CHAT_PRESET_ID) return true;
    if (agent?.session?.header?.agentPreset === SIDE_CHAT_PRESET_ID) return true;
    if (presets?.presetForSession?.(agent.session) === SIDE_CHAT_PRESET_ID) return true;
  } catch {
    return agent?.session?.header?.agentPreset === SIDE_CHAT_PRESET_ID;
  }
  return false;
}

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

async function readObservedEvents(sessionQuery, sessionId) {
  const observed = await sessionQuery.observeSession(sessionId);
  try {
    return [...(observed?.events ?? [])];
  } finally {
    if (typeof observed?.[Symbol.asyncDispose] === 'function') {
      await observed[Symbol.asyncDispose]();
    } else if (typeof observed?.[Symbol.dispose] === 'function') {
      observed[Symbol.dispose]();
    }
  }
}

/**
 * 装配侧聊 Host 底座服务。
 *
 * @param {object} ctx - 插件上下文。
 */
export function apply(ctx) {
  const selectChains = new Map();
  const promoteLocks = new Map();

  const serialize = (map, key, task) => {
    const previous = map.get(key) ?? Promise.resolve();
    const run = previous.then(task, task);
    const tail = run.then(() => undefined, () => undefined);
    map.set(key, tail);
    return run.finally(() => {
      if (map.get(key) === tail) map.delete(key);
    });
  };

  // 注册侧聊专用无工具预设（plugins: []）。
  ctx.inject(['agentPresets'], (scoped) => {
    scoped.effect(async () => {
      try {
        return await scoped.agentPresets.register({
          id: SIDE_CHAT_PRESET_ID,
          name: '侧聊专用',
          description: '临时侧聊专用无工具预设',
          order: 999,
          plugins: [],
        });
      } catch (error) {
        ctx.logger?.warn?.(`${name}: 注册侧聊专用预设失败：${String(error?.message ?? error)}`);
        return undefined;
      }
    }, `${name}: preset`);
  });

  // 强制工具隔离：屏蔽全局或继承注入的工具，只针对侧聊 preset 会话生效。
  ctx.on('agent/created', ({ agent }) => {
    try {
      if (!isSideChatAgent(ctx, agent)) return;
      agent?.ctx?.tools?.restrict?.({ allow: [] });
    } catch (error) {
      ctx.logger?.warn?.(`${name}: 限制侧聊会话工具失败：${String(error?.message ?? error)}`);
    }
  });

  const registryInstance = () => {
    const filePath = resolveRegistryPath(process.env);
    return filePath === null ? null : createSideChatRegistry({ filePath });
  };

  const handleSelectModel = async (payload) => {
    const sessionId = payload?.sessionId;
    const provider = payload?.provider;
    const model = payload?.model;
    const reasoningEffort = payload?.reasoningEffort;
    if (typeof sessionId !== 'string' || sessionId.trim() === '') {
      return badRequest('sessionId must be a non-empty string');
    }
    if (typeof provider !== 'string' || provider.trim() === '') {
      return badRequest('provider must be a non-empty string');
    }
    if (typeof model !== 'string' || model.trim() === '') {
      return badRequest('model must be a non-empty string');
    }
    if (reasoningEffort !== undefined && (typeof reasoningEffort !== 'string' || reasoningEffort === '')) {
      return badRequest('reasoningEffort must be a non-empty string');
    }

    return serialize(selectChains, sessionId, async () => {
      const sessionController = ctx.get('sessionController');
      const llm = ctx.get('llm');
      if (!sessionController || !llm) {
        return {
          ok: false,
          error: { code: 'gateway/internal', message: 'sessionController or llm service unavailable', details: {} },
        };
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

      try {
        const available = await llm.isModelInCatalog(provider, model);
        if (!available) {
          return {
            ok: false,
            error: {
              code: 'session/model-unavailable',
              message: 'Select an available model before sending a message.',
              details: { provider, model },
            },
          };
        }
        const selected = {
          provider,
          model,
          ...(reasoningEffort === undefined ? {} : { reasoningEffort }),
        };
        await llm.resolveCallConfig(selected);
        // 只写本会话的 model/selection 事件，绝不调用 agentDefaultModel.saveSelection。
        agent.model.select(selected);
        try {
          registryInstance()?.setLastModel(selected);
        } catch (err) {
          ctx.logger?.warn?.(`${name}: 记录侧聊上次所选模型失败：${String(err?.message ?? err)}`);
        }
        return { ok: true, value: { selected: { ...selected } } };
      } catch (error) {
        return toRpcFailure(error, 'session/model-unavailable');
      }
    });
  };

  const handleGetForParent = async (payload) => {
    const parentSessionId = payload?.parentSessionId;
    if (typeof parentSessionId !== 'string' || parentSessionId.trim() === '') {
      return badRequest('parentSessionId must be a non-empty string');
    }
    const registry = registryInstance();
    if (!registry) {
      return {
        ok: false,
        error: { code: 'gateway/internal', message: 'side-chat registry path unavailable (missing DSH_HOME)', details: {} },
      };
    }
    const lastModel = registry.getLastModel();
    const entry = registry.findActiveByParent(parentSessionId);
    if (!entry) {
      return { ok: true, value: { active: null, lastModel } };
    }
    const sessionQuery = ctx.get('sessionQuery');
    const workspaceRegistry = ctx.get('workspaceRegistry');
    try {
      if (workspaceRegistry?.archivedSessionIds?.includes(entry.sideSessionId)) {
        registry.upsert(entry.sideSessionId, { status: 'archived' });
        return { ok: true, value: { active: null, lastModel } };
      }
      if (sessionQuery) {
        const allSessions = await sessionQuery.listSessions();
        if (!allSessions.some((row) => row?.header?.id === entry.sideSessionId)) {
          registry.upsert(entry.sideSessionId, { status: 'missing' });
          return { ok: true, value: { active: null, lastModel } };
        }
      }
      return { ok: true, value: { active: entry, lastModel } };
    } catch (error) {
      return toRpcFailure(error, 'gateway/internal');
    }
  };

  const handleBindParent = (payload) => {
    const parentSessionId = payload?.parentSessionId;
    const sideSessionId = payload?.sideSessionId;
    if (typeof parentSessionId !== 'string' || parentSessionId.trim() === '') {
      return badRequest('parentSessionId must be a non-empty string');
    }
    if (typeof sideSessionId !== 'string' || sideSessionId.trim() === '') {
      return badRequest('sideSessionId must be a non-empty string');
    }
    const registry = registryInstance();
    if (!registry) {
      return {
        ok: false,
        error: { code: 'gateway/internal', message: 'side-chat registry path unavailable (missing DSH_HOME)', details: {} },
      };
    }
    const patch = {
      parentSessionId,
      status: 'active',
    };
    if (typeof payload?.workspaceId === 'string') patch.workspaceId = payload.workspaceId;
    if (typeof payload?.title === 'string') patch.title = payload.title;
    if (typeof payload?.draft === 'string') patch.draft = payload.draft;
    if (Array.isArray(payload?.quotes)) patch.quotes = payload.quotes;

    const entry = registry.upsert(sideSessionId, patch);
    if (
      payload?.lastModel &&
      typeof payload.lastModel === 'object' &&
      typeof payload.lastModel.provider === 'string' &&
      typeof payload.lastModel.model === 'string'
    ) {
      registry.setLastModel(payload.lastModel);
    }
    return { ok: true, value: { entry } };
  };

  const handleDiscard = async (payload) => {
    const sideSessionId = payload?.sideSessionId;
    if (typeof sideSessionId !== 'string' || sideSessionId.trim() === '') {
      return badRequest('sideSessionId must be a non-empty string');
    }
    return serialize(promoteLocks, sideSessionId, async () => {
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
      try {
        await workspaceRegistry.archiveSession(sideSessionId, { stopActivity: true });
        registry.upsert(sideSessionId, { status: 'discarded' });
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

    return serialize(promoteLocks, sideSessionId, async () => {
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

      const finishFormal = async (formalSessionId, reused) => {
        if (title !== '') {
          await sessionController.rename({ sessionId: formalSessionId, title });
        }
        await workspaceRegistry.archiveSession(sideSessionId);
        registry.upsert(sideSessionId, {
          formalSessionId,
          status: 'formal',
          ...(title !== '' ? { title } : {}),
        });
        return { ok: true, value: { formalSessionId, reused } };
      };

      try {
        // 1. 优先命中登记表已记录的 formalSessionId。
        const existing = registry.get(sideSessionId);
        if (existing?.formalSessionId) {
          const allSessions = await sessionQuery.listSessions();
          if (allSessions.some((row) => row?.header?.id === existing.formalSessionId)) {
            return await finishFormal(existing.formalSessionId, true);
          }
        }

        // 2. 登记表丢失或未落盘时，按侧聊首条 user/message 的 id 回查已 seeded 的 fork 子会话。
        const sideEvents = await readObservedEvents(sessionQuery, sideSessionId);
        const anchorEvent = sideEvents.find(
          (event) => event?.type === 'user/message' && event?.data?.id !== undefined,
        );
        const anchorMessageId = anchorEvent?.data?.id;
        if (anchorMessageId !== undefined) {
          const allSessions = await sessionQuery.listSessions();
          for (const row of allSessions) {
            const candidateId = row?.header?.id;
            if (!candidateId || candidateId === sideSessionId || row?.header?.isSeeded !== true) {
              continue;
            }
            const candidateEvents = await readObservedEvents(sessionQuery, candidateId);
            const matched = candidateEvents.some(
              (event) => event?.type === 'user/message' && event?.data?.id === anchorMessageId,
            );
            if (matched) {
              registry.upsert(sideSessionId, { formalSessionId: candidateId, status: 'promoting' });
              return await finishFormal(candidateId, true);
            }
          }
        }

        // 3. 首次转正：写入 promoting 状态后原生 fork（不传 origin），落盘 formalSessionId 再改名与归档。
        registry.upsert(sideSessionId, { status: 'promoting' });
        const forked = await sessionController.fork({ sessionId: sideSessionId });
        const formalSessionId = forked.sessionId;
        registry.upsert(sideSessionId, { formalSessionId, status: 'promoting' });
        return await finishFormal(formalSessionId, false);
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
            services: {
              agentPresets: Boolean(ctx.get('agentPresets')),
              sessionController: Boolean(ctx.get('sessionController')),
              llm: Boolean(ctx.get('llm')),
              sessionQuery: Boolean(ctx.get('sessionQuery')),
              workspaceRegistry: Boolean(ctx.get('workspaceRegistry')),
            },
          },
        };
      case 'selectModel':
        return await handleSelectModel(payload);
      case 'getForParent':
        return await handleGetForParent(payload);
      case 'bindParent':
        return handleBindParent(payload);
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
