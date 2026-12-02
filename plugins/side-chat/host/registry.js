/**
 * 侧聊登记表的纯 JS 原子落盘模块。
 *
 * 路径严格跟随后端注入的 `DSH_HOME`（或测试显式覆盖的 `DSH_XLINK_SIDE_CHAT_ROOT`），
 * 缺失时返回 `null`，绝不猜真实用户家目录。
 *
 * @module xlink-side-chat/registry
 */
import { randomUUID } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, renameSync, unlinkSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

function sanitizeProfile(value) {
  if (typeof value !== 'string') return 'default';
  const trimmed = value.trim();
  if (trimmed === '' || trimmed === '.' || trimmed === '..') return 'default';
  const safe = trimmed.replace(/[^A-Za-z0-9._-]/g, '_');
  if (safe === '' || safe === '.' || safe === '..') return 'default';
  return safe;
}

/**
 * 解析侧聊登记表文件路径。
 *
 * @param {Record<string, string | undefined>} [env] - 进程环境变量。
 * @returns {string | null} 登记表 JSON 路径；缺少有效数据根时返回 `null`。
 */
export function resolveRegistryPath(env = process.env) {
  const override = env?.DSH_XLINK_SIDE_CHAT_ROOT;
  if (typeof override === 'string' && override.trim() !== '') {
    return join(override.trim(), 'registry.json');
  }
  const dshHome = env?.DSH_HOME;
  if (typeof dshHome !== 'string' || dshHome.trim() === '') {
    return null;
  }
  return join(dshHome.trim(), 'side-chat', sanitizeProfile(env?.DSH_PROFILE), 'registry.json');
}

export const MAX_DRAFT_BYTES = 32 * 1024;
export const MAX_QUOTE_BYTES = 8 * 1024;
export const MAX_TOTAL_QUOTES_BYTES = 24 * 1024;
/** 引用条数上限：让 2 KiB 包装余量对“很多小引用”也成立。 */
export const MAX_QUOTE_COUNT = 50;
/** 引用卡片格式包装（`[引用材料 N]\n...\n[/引用材料]\n\n`）的固定开销余量，避免满额引用+满额草稿被误拒。 */
export const MAX_QUOTE_WRAPPER_BYTES = 2 * 1024;
/** 发送内容的硬上限：草稿上限 + 新引用合计上限 + 引用包装余量，由 host 兜底。 */
export const MAX_SEND_BYTES = MAX_DRAFT_BYTES + MAX_TOTAL_QUOTES_BYTES + MAX_QUOTE_WRAPPER_BYTES;

function utf8Bytes(value) {
  return Buffer.byteLength(String(value ?? ''), 'utf8');
}

function emptyStore() {
  return { version: 1, lastModel: null, entries: {}, parentStates: {}, threadStates: {} };
}

function normalizeDraft(value) {
  if (typeof value !== 'string') {
    throw new Error('draft 必须是字符串');
  }
  if (utf8Bytes(value) > MAX_DRAFT_BYTES) {
    throw new Error(`draft 超过 ${MAX_DRAFT_BYTES} 字节 UTF-8 上限`);
  }
  return value;
}

function normalizeQuotes(value) {
  if (!Array.isArray(value)) {
    throw new Error('quotes 必须是数组');
  }
  if (value.length > MAX_QUOTE_COUNT) {
    throw new Error(`quotes 超过 ${MAX_QUOTE_COUNT} 条上限`);
  }
  let totalBytes = 0;
  return value.map((item) => {
    if (item === null || typeof item !== 'object' || Array.isArray(item)) {
      throw new Error('quote 项必须是对象');
    }
    if (typeof item.id !== 'string' || item.id.trim() === '') {
      throw new Error('quote.id 必须是非空字符串');
    }
    if (typeof item.text !== 'string') {
      throw new Error('quote.text 必须是字符串');
    }
    const bytes = utf8Bytes(item.text);
    if (bytes > MAX_QUOTE_BYTES) {
      throw new Error(`单条 quote 超过 ${MAX_QUOTE_BYTES} 字节 UTF-8 上限`);
    }
    totalBytes += bytes;
    if (totalBytes > MAX_TOTAL_QUOTES_BYTES) {
      throw new Error(`quotes 总计超过 ${MAX_TOTAL_QUOTES_BYTES} 字节 UTF-8 上限`);
    }
    return {
      id: item.id,
      text: item.text,
      bytes,
      ...(typeof item.expanded === 'boolean' ? { expanded: item.expanded } : {}),
    };
  });
}

function normalizePendingRequest(value) {
  if (value === null || value === undefined) return null;
  if (typeof value !== 'object' || Array.isArray(value)) {
    throw new Error('pendingRequest 必须是对象或 null');
  }
  if (typeof value.requestId !== 'string' || value.requestId.trim() === '') {
    throw new Error('pendingRequest.requestId 必须是非空字符串');
  }
  if (typeof value.text !== 'string') {
    throw new Error('pendingRequest.text 必须是字符串');
  }
  return {
    requestId: value.requestId,
    text: value.text,
    ...(typeof value.createdAt === 'number' && Number.isFinite(value.createdAt) ? { createdAt: value.createdAt } : {}),
  };
}

function normalizeParentContext(value) {
  if (value === null) return null;
  if (!Array.isArray(value?.turns) || typeof value.summary !== 'string'
    || !value.turns.every((turn) => typeof turn === 'string')) return undefined;
  return {
    turns: value.turns, summary: value.summary, truncated: value.truncated === true,
    capturedThroughSeq: Number.isSafeInteger(value.capturedThroughSeq) ? value.capturedThroughSeq : null,
  };
}

function normalizeParentState(raw) {
  if (raw === null || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const draft = typeof raw.draft === 'string' && utf8Bytes(raw.draft) <= MAX_DRAFT_BYTES ? raw.draft : '';
  let quotes = [];
  if (Array.isArray(raw.quotes)) {
    try {
      quotes = normalizeQuotes(raw.quotes);
    } catch {
      quotes = [];
    }
  }
  let pendingRequest = null;
  if (raw.pendingRequest) {
    try {
      pendingRequest = normalizePendingRequest(raw.pendingRequest);
    } catch {
      pendingRequest = null;
    }
  }
  const promotedFormalId =
    typeof raw.promotedFormalId === 'string' && raw.promotedFormalId.trim() !== '' ? raw.promotedFormalId : null;
  const promotedTitle = typeof raw.promotedTitle === 'string' ? raw.promotedTitle : '';
  const selectedModel = normalizeModel(raw.selectedModel);
  const parentContext = normalizeParentContext(raw.parentContext);
  return {
    draft,
    quotes,
    pendingRequest,
    ...(parentContext === undefined ? {} : { parentContext }),
    ...(selectedModel ? { selectedModel } : {}),
    promotedFormalId,
    promotedTitle,
    ...(typeof raw.updatedAt === 'number' ? { updatedAt: raw.updatedAt } : {}),
  };
}

function normalizeModel(selection) {
  if (selection === null || typeof selection !== 'object' || Array.isArray(selection)) return null;
  if (typeof selection.provider !== 'string' || selection.provider.trim() === '') return null;
  if (typeof selection.model !== 'string' || selection.model.trim() === '') return null;
  const out = {
    provider: selection.provider,
    model: selection.model,
  };
  if (typeof selection.reasoningEffort === 'string' && selection.reasoningEffort !== '') {
    out.reasoningEffort = selection.reasoningEffort;
  }
  return out;
}

function writeAtomicJson(filePath, data) {
  mkdirSync(dirname(filePath), { recursive: true });
  const tempPath = `${filePath}.${process.pid}.${randomUUID()}.tmp`;
  const payload = `${JSON.stringify(data, null, 2)}\n`;
  try {
    writeFileSync(tempPath, payload, 'utf8');
    renameSync(tempPath, filePath);
  } catch (error) {
    try {
      if (existsSync(tempPath)) unlinkSync(tempPath);
    } catch {
      // 忽略清理临时文件时的次生错误，保留原始写入失败。
    }
    throw error;
  }
}

/**
 * 创建绑定到指定文件路径的侧聊登记表读写器。
 *
 * @param {{ filePath: string }} options - 登记表路径。
 */
export function createSideChatRegistry({ filePath }) {
  if (typeof filePath !== 'string' || filePath.trim() === '') {
    throw new Error('侧聊登记表路径不能为空');
  }

  const load = () => {
    if (!existsSync(filePath)) return emptyStore();
    const raw = readFileSync(filePath, 'utf8');
    const parsed = JSON.parse(raw);
    if (
      parsed === null ||
      typeof parsed !== 'object' ||
      Array.isArray(parsed) ||
      parsed.entries === null ||
      typeof parsed.entries !== 'object' ||
      Array.isArray(parsed.entries)
    ) {
      throw new Error(`侧聊登记表格式非法：${filePath}`);
    }
    return {
      version: 1,
      lastModel: normalizeModel(parsed.lastModel ?? null),
      entries: { ...parsed.entries },
      parentStates:
        parsed.parentStates !== null && typeof parsed.parentStates === 'object' && !Array.isArray(parsed.parentStates)
          ? { ...parsed.parentStates }
          : {},
      threadStates: { ...parsed.threadStates },
    };
  };

  const get = (sideSessionId) => {
    if (typeof sideSessionId !== 'string' || sideSessionId === '') return null;
    const store = load();
    return store.entries[sideSessionId] ?? null;
  };

  const list = () => Object.values(load().entries);

  const findActiveByParent = (parentSessionId) => {
    if (typeof parentSessionId !== 'string' || parentSessionId === '') return null;
    const matches = list()
      .filter(
        (entry) =>
          entry &&
          entry.parentSessionId === parentSessionId &&
          !entry.threadId &&
          (entry.status === 'active' || entry.status === 'promoting'),
      )
      .sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
    return matches[0] ?? null;
  };

  const findByFormalId = (formalSessionId) => {
    if (typeof formalSessionId !== 'string' || formalSessionId === '') return null;
    return list().find((entry) => entry && entry.formalSessionId === formalSessionId) ?? null;
  };

  const getParentState = (parentSessionId, threadId) => {
    if (typeof parentSessionId !== 'string' || parentSessionId === '') return null;
    const store = load();
    return normalizeParentState(threadId
      ? store.threadStates[parentSessionId]?.[threadId]
      : store.parentStates[parentSessionId]);
  };

  const updateParentState = (store, parentSessionId, patch, threadId) => {
    if (typeof parentSessionId !== 'string' || parentSessionId.trim() === '') {
      throw new Error('parentSessionId 必须是非空字符串');
    }
    if (patch === null || typeof patch !== 'object' || Array.isArray(patch)) {
      throw new Error('parentState patch 必须是普通对象');
    }
    const states = threadId ? { ...store.threadStates[parentSessionId] } : store.parentStates;
    const stateId = threadId ?? parentSessionId;
    const existing = normalizeParentState(states[stateId]) ?? {
      draft: '',
      quotes: [],
      pendingRequest: null,
      promotedFormalId: null,
      promotedTitle: '',
    };
    const next = { ...existing };
    if ('draft' in patch && patch.draft !== undefined) {
      next.draft = normalizeDraft(patch.draft);
    }
    if ('quotes' in patch && patch.quotes !== undefined) {
      next.quotes = normalizeQuotes(patch.quotes);
    }
    if ('parentContext' in patch) next.parentContext = normalizeParentContext(patch.parentContext);
    if ('pendingRequest' in patch) {
      next.pendingRequest = normalizePendingRequest(patch.pendingRequest);
    }
    if ('selectedModel' in patch) {
      if (patch.selectedModel === null) delete next.selectedModel;
      else next.selectedModel = normalizeModel(patch.selectedModel);
    }
    if ('promotedFormalId' in patch) {
      if (patch.promotedFormalId === null || patch.promotedFormalId === undefined) {
        next.promotedFormalId = null;
      } else if (typeof patch.promotedFormalId === 'string' && patch.promotedFormalId.trim() !== '') {
        next.promotedFormalId = patch.promotedFormalId;
      } else {
        throw new Error('promotedFormalId 必须是非空字符串或 null');
      }
    }
    if ('promotedTitle' in patch && patch.promotedTitle !== undefined) {
      if (typeof patch.promotedTitle !== 'string') {
        throw new Error('promotedTitle 必须是字符串');
      }
      next.promotedTitle = patch.promotedTitle;
    }
    next.updatedAt = Date.now();
    if (threadId) {
      store.threadStates = { ...store.threadStates, [parentSessionId]: { ...states, [stateId]: next } };
    } else {
      store.parentStates = { ...states, [stateId]: next };
    }
    return next;
  };

  const setParentState = (parentSessionId, patch, threadId) => {
    const store = load();
    const next = updateParentState(store, parentSessionId, patch, threadId);
    writeAtomicJson(filePath, store);
    return next;
  };

  const clearParentState = (parentSessionId) => {
    if (typeof parentSessionId !== 'string' || parentSessionId === '') return;
    const store = load();
    if (!(parentSessionId in store.parentStates)) return;
    delete store.parentStates[parentSessionId];
    writeAtomicJson(filePath, store);
  };

  const getLastModel = () => load().lastModel ?? null;

  const setLastModel = (selection) => {
    const normalized = normalizeModel(selection);
    if (!normalized) {
      throw new Error('lastModel 必须包含非空 provider 与 model');
    }
    const store = load();
    store.lastModel = normalized;
    writeAtomicJson(filePath, store);
    return normalized;
  };

  const upsert = (sideSessionId, patch, { parentState } = {}) => {
    if (typeof sideSessionId !== 'string' || sideSessionId.trim() === '') {
      throw new Error('sideSessionId 必须是非空字符串');
    }
    if (patch === null || typeof patch !== 'object' || Array.isArray(patch)) {
      throw new Error('登记表 patch 必须是普通对象');
    }
    const store = load();
    const existing = store.entries[sideSessionId] ?? {};
    const now = Date.now();
    const next = {
      ...existing,
      ...patch,
      sideSessionId,
      createdAt: existing.createdAt ?? now,
      updatedAt: now,
    };
    store.entries[sideSessionId] = next;
    if (parentState) updateParentState(store, next.parentSessionId, parentState, next.threadId);
    writeAtomicJson(filePath, store);
    return next;
  };

  const clear = () => {
    writeAtomicJson(filePath, emptyStore());
  };

  return {
    filePath,
    load,
    get,
    list,
    findActiveByParent,
    findByFormalId,
    getParentState,
    setParentState,
    clearParentState,
    getLastModel,
    setLastModel,
    upsert,
    clear,
  };
}
