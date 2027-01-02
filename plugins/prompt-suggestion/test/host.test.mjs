import assert from 'node:assert/strict'
import test, { after } from 'node:test'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const baseDir = mkdtempSync(join(tmpdir(), 'xps-host-'))
let dirSeq = 0
after(() => { rmSync(baseDir, { recursive: true, force: true }) })

async function loadPlugin(tag) {
  return import(`../host/index.js?test=${tag}`)
}

function makeCtx({
  officialPlugin = '',
  version = '0.4.1-alpha.1',
  runtimeVersion = '',
  streamText = '继续跑一下测试',
  failLlm = false,
  customRouteFails = false,
  onPrepare,
  assistantText = '改好了，测试也过了。',
  initialConfig = {},
  catalog = null,
  profileDir: providedProfileDir,
  turnEnd = { turn: 1, reason: { kind: 'completed' } },
} = {}) {
  const profileDir = providedProfileDir ?? join(baseDir, `profile-${++dirSeq}`)
  mkdirSync(profileDir, { recursive: true })
  const state = { routes: new Map(), streamOptions: [], calls: 0, profileDir, initialConfig }
  const entry = { options: { id: 'xlink-prompt-suggestion', name: 'xlink-prompt-suggestion', config: { ...initialConfig } } }
  const ctx = {
    fiber: { entry },
    effect(fn) { fn(); return () => {} },
    get(name) {
      if (name === 'connection') return { fetch: { register(route) { state.routes.set(route.path, route); return () => { state.routes.delete(route.path) } } } }
      if (name === 'profileContext') return { dir: profileDir, ...(runtimeVersion ? { runtimeVersion } : {}) }
      if (name === 'pluginManager') return {
        async listPlugins() {
          const rows = [{ entryId: 'include:xlink-prompt-suggestion', moduleName: 'xlink-prompt-suggestion', enabled: true, fiberPhase: 'active' }]
          if (officialPlugin) rows.push({ entryId: 'include:official', moduleName: officialPlugin, enabled: true, fiberPhase: 'active' })
          return rows
        },
        async listBundles() { return [{ name: '@deepseek-ai/dsh-base', version }] },
      }
      if (name === 'modelController') return {
        async catalog() {
          return catalog ?? { groups: [
            { id: 'deepseek-official', name: 'DeepSeek', models: [{ id: 'deepseek-flash', name: 'DeepSeek Flash' }] },
            { id: 'custom', name: 'Custom', models: [{ id: 'fast', name: 'Fast' }, { id: 'big', name: 'Big' }] },
          ] }
        },
      }
      if (name === 'sessionQuery') return {
        async readSurface() {
          return {
            events: [
              { type: 'user/message', data: { source: { kind: 'user' }, content: [{ type: 'text', text: '帮我修一下登录' }] } },
              { type: 'user/message', data: { source: { kind: 'skill' }, content: [{ type: 'text', text: 'SYNTHETIC CONTEXT SHOULD NOT BE SENT' }] } },
              { type: 'assistant/message', data: { message: { content: [{ type: 'text', text: assistantText }] } } },
            ],
          }
        },
        async readSession() {
          return {
            events: [
              { type: 'request/header', data: { header: { config: { provider: 'deepseek-official', model: 'deepseek-flash' } } } },
              ...(turnEnd ? [{ type: 'turn/end', data: turnEnd }] : []),
            ],
          }
        },
      }
      if (name === 'llm') return {
        async resolveModelInfo() { return { reasoning: { efforts: [{ id: 'low' }, { id: 'high' }] } } },
        async prepareCall(config) {
          onPrepare?.(config)
          if (customRouteFails && config.provider === 'custom') throw new Error('custom unavailable')
          return {
            config,
            async *stream(options) {
              state.calls += 1
              state.streamOptions.push(options)
              if (failLlm) throw new Error('boom')
              yield { type: 'text-delta', index: 0, text: streamText }
              yield { type: 'finish', reason: { kind: 'stop' } }
            },
          }
        },
      }
      return undefined
    },
  }
  return { ctx, state }
}

function route(state, path) {
  const found = state.routes.get(path)
  assert.ok(found, `route ${path} must be registered`)
  return found
}

const suggestionPost = (state, id = 's1') => route(state, '/api/xlink-prompt-suggestion').fetch(new Request('http://x/api/xlink-prompt-suggestion', {
  method: 'POST',
  body: JSON.stringify({ sessionId: id }),
}))

test('POST defaults to the conversation model and sends only real user messages', async () => {
  const { apply } = await loadPlugin('normal')
  const { ctx, state } = makeCtx({ streamText: '```\n建议：继续跑一下测试\n```' })
  apply(ctx, {})
  const main = route(state, '/api/xlink-prompt-suggestion')
  assert.deepEqual(main.methods, ['GET', 'POST'])
  const response = await suggestionPost(state)
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), { suggestion: '继续跑一下测试', yielded: false })
  assert.equal(state.calls, 1)
  const options = state.streamOptions[0]
  assert.equal(options.provider, 'deepseek-official')
  assert.equal(options.model, 'deepseek-flash')
  assert.equal(options.reasoningEffort, 'low')
  assert.equal(options.maxTokens, 160)
  const prompt = options.messages[0].content[0].text
  assert.match(prompt, /帮我修一下登录/)
  assert.match(prompt, /改好了/)
  assert.doesNotMatch(prompt, /SYNTHETIC CONTEXT/)
})

test('long assistant replies keep their full ending in the suggestion context', async () => {
  const { apply } = await loadPlugin('long-reply')
  const longReply = `${'前面的分析内容。'.repeat(5000)}最后一句完整结尾`
  const { ctx, state } = makeCtx({ assistantText: longReply })
  apply(ctx, {})
  await suggestionPost(state)
  const prompt = state.streamOptions[0].messages[0].content[0].text
  assert.match(prompt, /最后一句完整结尾/)
  assert.doesNotMatch(prompt, /有没有长…/)
})

test('a configured model overrides the conversation model, and falls back when unavailable', async () => {
  const { apply } = await loadPlugin('custom')
  const { ctx, state } = makeCtx({ initialConfig: { model: { provider: 'custom', model: 'fast' } } })
  apply(ctx, { model: { provider: 'custom', model: 'fast' } })
  const response = await suggestionPost(state)
  assert.deepEqual(await response.json(), { suggestion: '继续跑一下测试', yielded: false })
  assert.equal(state.streamOptions[0].provider, 'custom')
  assert.equal(state.streamOptions[0].model, 'fast')

  const broken = makeCtx({ initialConfig: { model: { provider: 'custom', model: 'fast' } }, customRouteFails: true })
  const plugin = await loadPlugin('custom-fallback')
  plugin.apply(broken.ctx, { model: { provider: 'custom', model: 'fast' } })
  const fallback = await suggestionPost(broken.state)
  assert.deepEqual(await fallback.json(), { suggestion: '继续跑一下测试', yielded: false })
  assert.equal(broken.state.streamOptions[0].provider, 'deepseek-official')
  assert.equal(broken.state.streamOptions[0].model, 'deepseek-flash')
})

test('取消指定模型的建议请求后不再回退调用会话模型', async () => {
  const { apply } = await loadPlugin('abort-fallback')
  const controller = new AbortController()
  const attempts = []
  const { ctx, state } = makeCtx({
    initialConfig: { model: { provider: 'custom', model: 'fast' } },
    onPrepare(config) {
      attempts.push(config.provider)
      controller.abort()
      throw controller.signal.reason
    },
  })
  apply(ctx, state.initialConfig)
  const response = await route(state, '/api/xlink-prompt-suggestion').fetch(new Request('http://x/api/xlink-prompt-suggestion', {
    method: 'POST',
    body: JSON.stringify({ sessionId: 's1' }),
    signal: controller.signal,
  }))
  assert.equal((await response.json()).suggestion, '')
  assert.deepEqual(attempts, ['custom'])
})

test('settings endpoints read the catalog and persist the chosen model in the profile file', async () => {
  const { apply } = await loadPlugin('settings')
  const { ctx, state } = makeCtx()
  apply(ctx, {})
  const settings = route(state, '/api/xlink-prompt-suggestion/settings')
  const initial = await (await settings.fetch(new Request('http://x/api/xlink-prompt-suggestion/settings', { method: 'GET' }))).json()
  assert.equal(initial.model, null)
  assert.equal(initial.groups.length, 2)
  assert.deepEqual(initial.groups[1], { id: 'custom', name: 'Custom', models: [{ id: 'fast', name: 'Fast' }, { id: 'big', name: 'Big' }] })

  const saved = await (await settings.fetch(new Request('http://x/api/xlink-prompt-suggestion/settings', {
    method: 'POST',
    body: JSON.stringify({ model: { provider: 'custom', model: 'big' } }),
  }))).json()
  assert.equal(saved.ok, true)
  assert.deepEqual(saved.model, { provider: 'custom', model: 'big' })
  const onDisk = JSON.parse(readFileSync(join(state.profileDir, 'xlink-prompt-suggestion.json'), 'utf8'))
  assert.deepEqual(onDisk.model, { provider: 'custom', model: 'big' })

  const refreshed = await (await settings.fetch(new Request('http://x/api/xlink-prompt-suggestion/settings', { method: 'GET' }))).json()
  assert.deepEqual(refreshed.model, { provider: 'custom', model: 'big' })
  const second = await suggestionPost(state)
  assert.equal((await second.json()).suggestion, '继续跑一下测试')
  assert.equal(state.streamOptions[0].provider, 'custom')
  assert.equal(state.streamOptions[0].model, 'big')

  const cleared = await (await settings.fetch(new Request('http://x/api/xlink-prompt-suggestion/settings', { method: 'POST', body: JSON.stringify({ model: null }) }))).json()
  assert.equal(cleared.ok, true)
  assert.equal(cleared.model, null)
  assert.equal(JSON.parse(readFileSync(join(state.profileDir, 'xlink-prompt-suggestion.json'), 'utf8')).model, null)

  const rejected = await settings.fetch(new Request('http://x/api/xlink-prompt-suggestion/settings', {
    method: 'POST',
    body: JSON.stringify({ model: { provider: 'missing', model: 'none' } }),
  }))
  assert.equal(rejected.status, 400)
  assert.equal((await rejected.json()).error, 'model-not-configured')
})

test('a new plugin instance reads the persisted selection after a restart', async () => {
  const first = makeCtx()
  const pluginA = await loadPlugin('persist-a')
  pluginA.apply(first.ctx, {})
  await route(first.state, '/api/xlink-prompt-suggestion/settings').fetch(new Request('http://x/api/xlink-prompt-suggestion/settings', {
    method: 'POST',
    body: JSON.stringify({ model: { provider: 'custom', model: 'fast' } }),
  }))
  const second = makeCtx({ profileDir: first.state.profileDir })
  const pluginB = await loadPlugin('persist-b')
  pluginB.apply(second.ctx, {})
  const status = await (await route(second.state, '/api/xlink-prompt-suggestion/settings').fetch(new Request('http://x/api/xlink-prompt-suggestion/settings', { method: 'GET' }))).json()
  assert.deepEqual(status.model, { provider: 'custom', model: 'fast' })
})

test('GET and POST yield when an official suggestion plugin is active', async () => {
  const { apply } = await loadPlugin('official')
  const { ctx, state } = makeCtx({ officialPlugin: '@deepseek-ai/dsh-client-ui-prompt-suggestions' })
  apply(ctx, {})
  const main = route(state, '/api/xlink-prompt-suggestion')
  const body = await (await main.fetch(new Request('http://x/api/xlink-prompt-suggestion', { method: 'GET' }))).json()
  assert.equal(body.yielded, true)
  assert.match(body.reason, /official plugin/)
  const result = await (await suggestionPost(state)).json()
  assert.equal(result.yielded, true)
  assert.equal(result.suggestion, '')
  assert.equal(state.calls, 0)
})

test('yields on an unverified DSH runtime version and prefers profileContext version', async () => {
  const { apply } = await loadPlugin('version')
  const { ctx, state } = makeCtx({ version: '0.5.0' })
  apply(ctx, {})
  const main = route(state, '/api/xlink-prompt-suggestion')
  const body = await (await main.fetch(new Request('http://x/api/xlink-prompt-suggestion', { method: 'GET' }))).json()
  assert.equal(body.yielded, true)
  assert.match(body.reason, /0\.5\.0/)
  const result = await (await suggestionPost(state)).json()
  assert.equal(result.yielded, true)
  assert.equal(state.calls, 0)

  const declared = await loadPlugin('declared-version')
  const declaredCtx = makeCtx({ version: '0.5.0', runtimeVersion: '0.4.1-alpha.1' })
  declared.apply(declaredCtx.ctx, {})
  const status = await (await route(declaredCtx.state, '/api/xlink-prompt-suggestion').fetch(new Request('http://x/api/xlink-prompt-suggestion', { method: 'GET' }))).json()
  assert.equal(status.yielded, false)
})

test('检测结果缓存 5 秒：已验证版本且无官方同类插件时不重复枚举插件', async () => {
  const { apply } = await loadPlugin('cache-negative')
  const { ctx, state } = makeCtx()
  let listPluginsCalls = 0
  let listBundlesCalls = 0
  const originalGet = ctx.get.bind(ctx)
  ctx.get = (name) => {
    const service = originalGet(name)
    if (name !== 'pluginManager' || !service) return service
    return {
      ...service,
      async listPlugins() { listPluginsCalls += 1; return service.listPlugins() },
      async listBundles() { listBundlesCalls += 1; return service.listBundles() },
    }
  }
  apply(ctx, {})
  const main = route(state, '/api/xlink-prompt-suggestion')
  const status = async () => (await main.fetch(new Request('http://x/api/xlink-prompt-suggestion', { method: 'GET' }))).json()

  assert.deepEqual(await status(), { yielded: false, reason: '' })
  assert.deepEqual(await status(), { yielded: false, reason: '' }, '空 reason 在 TTL 内也应命中缓存')
  const post = await (await suggestionPost(state)).json()
  assert.equal(post.yielded, false)
  assert.equal(post.suggestion, '继续跑一下测试')
  assert.equal(listPluginsCalls, 1, '5 秒内只应枚举一次插件')
  assert.equal(listBundlesCalls, 1, '回退读取版本也只应发生一次')
})

test('LLM failure is fail-open and returns an empty suggestion', async () => {
  const { apply } = await loadPlugin('failure')
  const { ctx, state } = makeCtx({ failLlm: true })
  apply(ctx, {})
  const response = await suggestionPost(state)
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), { suggestion: '', yielded: false })
  assert.equal(state.calls, 1)
  assert.equal(existsSync(join(state.profileDir, 'xlink-prompt-suggestion.log')), false)
})

test('常规请求与失败都不再往 profile 目录同步写调试日志', async () => {
  const { apply } = await loadPlugin('no-debug-log')
  const { ctx, state } = makeCtx()
  apply(ctx, {})
  const response = await suggestionPost(state)
  assert.deepEqual(await response.json(), { suggestion: '继续跑一下测试', yielded: false })
  assert.equal(existsSync(join(state.profileDir, 'xlink-prompt-suggestion.log')), false)
})

test('取消、失败或缺少 turn/end 的回合不生成建议也不调模型', async () => {
  for (const [label, turnEnd] of [
    ['aborted', { turn: 2, reason: { kind: 'aborted', reason: { kind: 'user' } } }],
    ['error', { turn: 2, reason: { kind: 'error', error: { message: 'boom' } } }],
    ['missing', null],
  ]) {
    const { apply } = await loadPlugin(`turn-end-${label}`)
    const { ctx, state } = makeCtx({ turnEnd })
    apply(ctx, {})
    const response = await suggestionPost(state)
    assert.deepEqual(await response.json(), { suggestion: '', yielded: false }, label)
    assert.equal(state.calls, 0, label)
  }
})
