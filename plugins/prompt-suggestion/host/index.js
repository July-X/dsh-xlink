// Host half: one small model call that predicts the user's next message from the tail of the session.
// The client half renders the suggestion and fills the draft on Tab; nothing is sent for the user.
// Smart yield: when the running DSH already ships an official suggestion capability, or its runtime
// version is not one this plugin was verified against, every request reports yielded and no model is called.
// Generation model: follows the conversation's current model by default; a configured model from the
// profile's routable catalog can override it (stored as xlink-prompt-suggestion.json in the profile directory,
// so it survives kernel switches and never restarts this plugin).

import { appendFileSync, readFileSync, renameSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

export const name = 'xlink-prompt-suggestion'
export const inject = ['connection', 'llm', 'sessionQuery']

const ROUTE = '/api/xlink-prompt-suggestion'
const SETTINGS_ROUTE = '/api/xlink-prompt-suggestion/settings'
const HISTORY_MESSAGES = 6
const MAX_CONTEXT_CHARS = 24000
const MAX_OUTPUT_TOKENS = 160
const MAX_SUGGESTION_CHARS = 200
const TIMEOUT_MS = 15000
const SETTINGS_FILE = 'xlink-prompt-suggestion.json'
// 官方版本更新后，先退避让位；确认新版本仍没有官方建议功能后再提高这里的基线。
const VERIFIED_RUNTIME_VERSION = '0.4.1-alpha.1'
// 只认 @deepseek-ai/ 官方模块里的建议同类插件，避免误伤 plugin/creation recommendations。
const OFFICIAL_ROW_PATTERN = /suggest|ghost|autocomplete|tab-?complete|next-?(?:prompt|message)|follow-?up|quick-?reply/i
const DETECTION_TTL_MS = 5000

const SYSTEM_PROMPT = [
  'You suggest what the user will type next in an ongoing conversation with an AI coding assistant.',
  'Read the recent messages and write ONE short message the user is most likely to send next, in the same language the user has been using.',
  "Write it from the user's point of view as a direct next request or follow-up. Return only that message text: no quotes, no prefix, no explanation, no code block.",
  'The latest assistant message is complete at its end; never suggest asking the assistant to finish or restore a truncated answer.',
  'If no sensible suggestion exists, return nothing. Keep it under 30 words or 60 Chinese characters.',
].join('\n')

let detectionCache = { at: 0, reason: '' }

function runtimeVersionFromEnv() {
  const installDir = process.env?.DSH_INSTALL_DIR
  if (!installDir) return ''
  try {
    const manifest = JSON.parse(readFileSync(join(installDir, 'package.json'), 'utf8'))
    return typeof manifest?.version === 'string' ? manifest.version : ''
  } catch {
    return ''
  }
}

async function runtimeVersion(ctx) {
  const declared = ctx.get('profileContext')?.runtimeVersion
  if (typeof declared === 'string' && declared) return declared
  try {
    const manager = ctx.get('pluginManager')
    if (manager && typeof manager.listBundles === 'function') {
      const bundles = await manager.listBundles()
      const base = Array.isArray(bundles) ? bundles.find((bundle) => bundle?.name === '@deepseek-ai/dsh-base') : undefined
      if (typeof base?.version === 'string' && base.version) return base.version
    }
  } catch {
    // 读不到版本时再试环境变量；都没有就只靠能力标记判断。
  }
  return runtimeVersionFromEnv()
}

async function detectOfficialReason(ctx) {
  const now = Date.now()
  if (detectionCache.reason && now - detectionCache.at < DETECTION_TTL_MS) {
    return detectionCache.reason
  }
  let reason = ''
  try {
    const manager = ctx.get('pluginManager')
    if (manager && typeof manager.listPlugins === 'function') {
      const rows = await manager.listPlugins()
      for (const row of rows ?? []) {
        if (!row || row.enabled === false) continue
        const moduleName = typeof row.moduleName === 'string' ? row.moduleName : ''
        if (!moduleName.startsWith('@deepseek-ai/')) continue
        if (OFFICIAL_ROW_PATTERN.test(moduleName)) {
          reason = `official plugin ${moduleName}`
          break
        }
      }
    }
  } catch {
    // 探测失败不影响基础判断。
  }
  if (!reason) {
    const version = await runtimeVersion(ctx)
    if (version && version !== VERIFIED_RUNTIME_VERSION) {
      reason = `DSH runtime ${version} is not the verified ${VERIFIED_RUNTIME_VERSION}; yielding to the official version`
    }
  }
  detectionCache = { at: now, reason }
  return reason
}

function normalizeModel(value) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return undefined
  if (typeof value.provider !== 'string' || !value.provider) return undefined
  if (typeof value.model !== 'string' || !value.model) return undefined
  return { provider: value.provider, model: value.model }
}

function settingsFilePath(ctx) {
  try {
    const dir = ctx.get('profileContext')?.dir
    return typeof dir === 'string' && dir ? join(dir, SETTINGS_FILE) : undefined
  } catch {
    return undefined
  }
}

function debugLog(ctx, entry) {
  const file = settingsFilePath(ctx)
  if (!file) return
  try {
    appendFileSync(file.replace(/\.json$/, '.log'), `${JSON.stringify({ time: new Date().toISOString(), ...entry })}\n`, 'utf8')
  } catch { /* 诊断日志失败不影响建议 */ }
}

function readSelection(ctx, initial, selection) {
  const file = settingsFilePath(ctx)
  if (file) {
    try {
      const parsed = JSON.parse(readFileSync(file, 'utf8'))
      if (parsed && typeof parsed === 'object' && Object.hasOwn(parsed, 'model')) return normalizeModel(parsed.model)
    } catch { /* 没写过或文件损坏时退回旧来源 */ }
  }
  if (selection && selection.set) return selection.value
  try {
    const current = ctx.fiber?.entry?.options?.config
    if (current && typeof current === 'object') return normalizeModel(current.model)
  } catch { /* 读取失败时用 apply 时的初始配置 */ }
  return normalizeModel(initial?.model)
}

function writeSelection(ctx, selection, next) {
  const file = settingsFilePath(ctx)
  if (file) {
    const temp = `${file}.tmp`
    writeFileSync(temp, `${JSON.stringify({ model: next }, null, 2)}\n`, 'utf8')
    renameSync(temp, file)
  }
  selection.set = true
  selection.value = next
}

function blocksText(content) {
  if (!Array.isArray(content)) return ''
  return content
    .filter((block) => block && block.type === 'text' && typeof block.text === 'string')
    .map((block) => block.text)
    .join('\n')
    .trim()
}

function recentMessages(events) {
  const messages = []
  for (const event of events ?? []) {
    if (event?.type === 'user/message') {
      const message = event.data
      // Skip synthetic user-role context (skills, notices, goal rounds): only real human prompts.
      if (message?.source?.kind !== 'user') continue
      const text = blocksText(message.content)
      if (text) messages.push({ role: 'user', text })
    } else if (event?.type === 'assistant/message') {
      const text = blocksText(event.data?.message?.content)
      if (text) messages.push({ role: 'assistant', text })
    }
  }
  // Never cut a message at the end with an ellipsis: the model would read that as a truncated reply
  // and suggest asking the assistant to finish it. Keep recent messages whole; drop older ones by budget,
  // and for an oversized newest reply omit only its beginning while keeping the ending complete.
  const candidates = messages.slice(-HISTORY_MESSAGES)
  const selected = []
  let total = 0
  for (let index = candidates.length - 1; index >= 0; index -= 1) {
    const message = candidates[index]
    const isLatest = index === candidates.length - 1
    let text = message.text
    if (isLatest && text.length > MAX_CONTEXT_CHARS) {
      text = `[Earlier part of this assistant reply omitted; its ending below is complete]\n${text.slice(-MAX_CONTEXT_CHARS)}`
    }
    if (!isLatest && total + text.length > MAX_CONTEXT_CHARS) break
    selected.unshift({ role: message.role, text })
    total += text.length
  }
  return selected
}

function lastRoute(events) {
  for (let index = (events?.length ?? 0) - 1; index >= 0; index -= 1) {
    const event = events[index]
    if (event?.type !== 'request/header') continue
    const config = event.data?.header?.config
    if (typeof config?.provider === 'string' && typeof config?.model === 'string') {
      return { provider: config.provider, model: config.model }
    }
  }
  return undefined
}

function cleanSuggestion(raw) {
  let text = typeof raw === 'string' ? raw.trim() : ''
  if (!text) return ''
  text = text.replace(/^```[a-zA-Z]*\s*/, '').replace(/```\s*$/, '').trim()
  const line = text.split(/\r?\n/).map((item) => item.trim()).find(Boolean) ?? ''
  let suggestion = line
    .replace(/^(?:建议(?:输入)?|Suggestion|Next)[:：]\s*/i, '')
    .replace(/^["'`“”‘’]+/, '')
    .replace(/["'`“”‘’]+$/, '')
    .trim()
  if (suggestion.length > MAX_SUGGESTION_CHARS) suggestion = suggestion.slice(0, MAX_SUGGESTION_CHARS)
  return suggestion
}

async function generateForRoute(llm, route, messages, sessionId, signal) {
  let reasoningEffort
  try {
    const info = await llm.resolveModelInfo(route.provider, route.model, signal)
    const lowest = info?.reasoning?.efforts?.[0]
    if (typeof lowest?.id === 'string' && lowest.id) reasoningEffort = lowest.id
  } catch {
    // 档位只为省 token/提速，读不到就用路由默认。
  }
  const config = {
    provider: route.provider,
    model: route.model,
    maxTokens: MAX_OUTPUT_TOKENS,
    ...(reasoningEffort ? { reasoningEffort } : {}),
  }
  const call = await llm.prepareCall(config, signal)
  const input = `Recent conversation messages as JSON:\n${JSON.stringify(messages)}\n\nSuggest the user's next message.`
  let raw = ''
  let finish
  for await (const chunk of call.stream({
    ...call.config,
    messages: [{ role: 'user', content: [{ type: 'text', text: input }] }],
    system: SYSTEM_PROMPT,
    sessionId,
    purpose: 'xlink-prompt-suggestion',
    signal,
  })) {
    if (chunk?.type === 'text-delta' && typeof chunk.text === 'string') raw += chunk.text
    else if (chunk?.type === 'finish') finish = chunk.reason
  }
  if (finish && finish.kind !== 'stop' && finish.kind !== 'max-tokens') {
    throw new Error(`suggestion model finished with ${finish.kind}`)
  }
  return cleanSuggestion(raw)
}

async function suggest(ctx, sessionId, signal, initial, selection) {
  const query = ctx.get('sessionQuery')
  const llm = ctx.get('llm')
  if (!query || !llm) return ''
  const [surface, log] = await Promise.all([
    query.readSurface(sessionId),
    query.readSession(sessionId),
  ])
  const messages = recentMessages(surface?.events)
  if (messages.length === 0) return ''
  const sessionRoute = lastRoute(log?.events)
  const preferred = readSelection(ctx, initial, selection)
  const candidates = []
  if (preferred) candidates.push(preferred)
  if (sessionRoute && (!preferred || preferred.provider !== sessionRoute.provider || preferred.model !== sessionRoute.model)) {
    candidates.push(sessionRoute)
  }
  for (const route of candidates) {
    try {
      return await generateForRoute(llm, route, messages, sessionId, signal)
    } catch (error) {
      // 自定义模型不可用/请求失败时退回当前对话模型；都失败才返回空建议。
      debugLog(ctx, { event: 'route-error', provider: route.provider, model: route.model, error: String(error?.message ?? error) })
    }
  }
  return ''
}

async function selectableGroups(ctx) {
  try {
    const controller = ctx.get('modelController')
    if (controller && typeof controller.catalog === 'function') {
      const catalog = await controller.catalog()
      const groups = Array.isArray(catalog?.groups) ? catalog.groups : []
      const mapped = groups.map((group) => ({
        id: String(group?.id ?? ''),
        name: String(group?.name ?? group?.id ?? ''),
        models: (Array.isArray(group?.models) ? group.models : [])
          .map((model) => ({ id: String(model?.id ?? ''), name: String(model?.name ?? model?.id ?? '') }))
          .filter((model) => model.id),
      })).filter((group) => group.id && group.models.length > 0)
      if (mapped.length > 0) return mapped
    }
  } catch {
    // 回退到 llm 注册表。
  }
  try {
    const llm = ctx.get('llm')
    if (!llm) return []
    const providers = await llm.listProviders()
    const groups = []
    for (const provider of providers ?? []) {
      try {
        const models = await llm.listModels(provider.id)
        const list = (models ?? [])
          .map((model) => ({ id: String(model?.id ?? ''), name: String(model?.name ?? model?.id ?? '') }))
          .filter((model) => model.id)
        if (list.length > 0) groups.push({ id: provider.id, name: provider.name || provider.id, models: list })
      } catch { /* 该提供方没有目录时跳过 */ }
    }
    return groups
  } catch {
    return []
  }
}

async function settingsJson(ctx, initial, selection, extra = {}) {
  return {
    ...extra,
    model: readSelection(ctx, initial, selection) ?? null,
    groups: await selectableGroups(ctx),
  }
}

export function apply(ctx, initial = {}) {
  const selection = { set: false, value: undefined }
  ctx.effect(() => {
    const connection = ctx.get('connection')
    if (!connection || typeof connection.fetch?.register !== 'function') return undefined
    const disposeMain = connection.fetch.register({
      kind: 'exact',
      path: ROUTE,
      methods: ['GET', 'POST'],
      requestBody: 'buffered',
      fetch: async (request) => {
        if (request.method === 'GET') {
          const reason = await detectOfficialReason(ctx)
          return Response.json({ yielded: Boolean(reason), reason })
        }
        if (request.method !== 'POST') return new Response('', { status: 405 })
        let body
        try {
          body = await request.json()
        } catch {
          return Response.json({ suggestion: '' }, { status: 400 })
        }
        const sessionId = typeof body?.sessionId === 'string' ? body.sessionId.trim() : ''
        if (!sessionId || sessionId.length > 200) return Response.json({ suggestion: '' }, { status: 400 })
        const reason = await detectOfficialReason(ctx)
        if (reason) {
          debugLog(ctx, { event: 'yielded', sessionId, reason })
          return Response.json({ suggestion: '', yielded: true, reason })
        }
        const started = Date.now()
        debugLog(ctx, { event: 'request', sessionId })
        const signal = AbortSignal.any([request.signal, AbortSignal.timeout(TIMEOUT_MS)])
        try {
          const suggestion = await suggest(ctx, sessionId, signal, initial, selection)
          debugLog(ctx, { event: 'result', sessionId, chars: suggestion.length, ms: Date.now() - started })
          return Response.json({ suggestion, yielded: false })
        } catch (error) {
          debugLog(ctx, { event: 'error', sessionId, error: String(error?.message ?? error), ms: Date.now() - started })
          // fail-open：建议失败只是没有提示，绝不影响对话。
          return Response.json({ suggestion: '' })
        }
      },
    })
    const disposeSettings = connection.fetch.register({
      kind: 'exact',
      path: SETTINGS_ROUTE,
      methods: ['GET', 'POST'],
      requestBody: 'buffered',
      fetch: async (request) => {
        if (request.method === 'GET') {
          return Response.json(await settingsJson(ctx, initial, selection, { ok: true }))
        }
        if (request.method !== 'POST') return new Response('', { status: 405 })
        let body
        try {
          body = await request.json()
        } catch {
          return Response.json({ ok: false, error: 'invalid-request' }, { status: 400 })
        }
        let next = null
        const groups = await selectableGroups(ctx)
        if (body?.model !== null && body?.model !== undefined) {
          next = normalizeModel(body.model)
          if (!next) return Response.json({ ok: false, error: 'invalid-model' }, { status: 400 })
          const available = groups.some((group) => group.id === next.provider && group.models.some((model) => model.id === next.model))
          if (!available) return Response.json({ ok: false, error: 'model-not-configured' }, { status: 400 })
        }
        try {
          writeSelection(ctx, selection, next)
          return Response.json({ ok: true, model: next, groups })
        } catch (error) {
          return Response.json({ ok: false, error: String(error?.message ?? error) }, { status: 500 })
        }
      },
    })
    return () => {
      try { disposeSettings?.() } catch { /* ignore */ }
      try { disposeMain?.() } catch { /* ignore */ }
    }
  }, `${name}: fetch routes`)
}
