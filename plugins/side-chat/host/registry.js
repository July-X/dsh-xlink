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

function emptyStore() {
  return { version: 1, lastModel: null, entries: {} };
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
          (entry.status === 'active' || entry.status === 'promoting'),
      )
      .sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
    return matches[0] ?? null;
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

  const upsert = (sideSessionId, patch) => {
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
    getLastModel,
    setLastModel,
    upsert,
    clear,
  };
}
