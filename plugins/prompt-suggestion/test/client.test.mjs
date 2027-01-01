import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, join } from 'node:path'

const here = dirname(fileURLToPath(import.meta.url))
const source = readFileSync(join(here, '..', 'client', 'client.js'), 'utf8')
let hookRuntime = null
const React = {
  createElement: (...args) => args,
  Fragment: Symbol('Fragment'),
  useEffect(fn, deps) { hookRuntime?.useEffect(fn, deps) },
  useRef(initial) { return hookRuntime ? hookRuntime.useRef(initial) : { current: initial } },
  useState(initial) {
    if (hookRuntime) return hookRuntime.useState(initial)
    return [typeof initial === 'function' ? initial() : initial, () => {}]
  },
  useSyncExternalStore() { return undefined },
}

function createRenderHarness() {
  let hooks = []
  let cursor = 0
  const runtime = {
    useRef(initial) {
      const index = cursor++
      if (!(index in hooks)) hooks[index] = { current: initial }
      return hooks[index]
    },
    useState(initial) {
      const index = cursor++
      if (!(index in hooks)) hooks[index] = { value: typeof initial === 'function' ? initial() : initial }
      const entry = hooks[index]
      const setState = (next) => {
        entry.value = typeof next === 'function' ? next(entry.value) : next
      }
      return [entry.value, setState]
    },
    useEffect(fn, deps) {
      const index = cursor++
      const prev = hooks[index]
      const changed = !prev || !deps || deps.length !== prev.deps.length
        || deps.some((dep, i) => !Object.is(dep, prev.deps[i]))
      if (changed) hooks[index] = { ...(prev || {}), deps, fn, pending: true }
    },
  }
  return {
    render(Component, props) {
      cursor = 0
      hookRuntime = runtime
      let tree
      try {
        tree = Component(props)
      } finally {
        hookRuntime = null
      }
      for (const entry of hooks) {
        if (!entry || !entry.pending) continue
        entry.pending = false
        if (typeof entry.cleanup === 'function') {
          entry.cleanup()
          entry.cleanup = undefined
        }
        const cleanup = entry.fn()
        if (typeof cleanup === 'function') entry.cleanup = cleanup
      }
      return tree
    },
    unmount() {
      for (const entry of hooks) {
        if (typeof entry?.cleanup === 'function') entry.cleanup()
      }
      hooks = []
    },
    getRefs() {
      return hooks.filter((entry) => entry && typeof entry === 'object' && 'current' in entry)
    },
  }
}
const fakeRequire = (name) => {
  if (name === 'react') return React
  throw new Error(`unexpected require ${name}`)
}

function loadFactory() {
  let definition
  const listeners = new Map()
  const win = {
    __ModuleLoader__: { load(def) { definition = def } },
    addEventListener(type, fn) {
      const list = listeners.get(type) || []
      list.push(fn)
      listeners.set(type, list)
    },
    removeEventListener(type, fn) {
      listeners.set(type, (listeners.get(type) || []).filter((item) => item !== fn))
    },
    dispatch(type, event) {
      for (const fn of [...(listeners.get(type) || [])]) fn(event)
    },
  }
  new Function('window', source)(win)
  assert.equal(definition.id, 'xlink-prompt-suggestion')
  const factory = definition.factory(fakeRequire)
  factory.window = win
  return factory
}

function makeCtx({ snapshot = [], services = {} } = {}) {
  const calls = { registered: [], components: [], disposed: 0, events: {}, fetchCalls: 0 }
  const ctx = {
    effect(fn) { return fn() },
    locale: { register() { return () => {} }, bind() { return (key) => key } },
    slots: {
      snapshot() { return snapshot },
      inject(key, callback) { return callback() },
      register(options, component) {
        calls.registered.push(options)
        calls.components.push({ options, component })
        calls.component = component
        return () => { calls.disposed += 1 }
      },
    },
    on(name, fn) { calls.events[name] = fn; return () => { delete calls.events[name] } },
    get(name) { return services[name] },
  }
  return { ctx, calls }
}

function withFetch(status, run) {
  const previous = globalThis.fetch
  const calls = { count: 0 }
  globalThis.fetch = async (url, init) => {
    calls.count += 1
    assert.equal(url, '/api/xlink-prompt-suggestion')
    assert.equal(init.method, 'GET')
    return { ok: true, status: 200, async json() { return status } }
  }
  return Promise.resolve(run(calls)).finally(() => { globalThis.fetch = previous })
}

function withFetchMock(handler, run) {
  const previous = globalThis.fetch
  const calls = { requests: [] }
  globalThis.fetch = async (url, init) => {
    calls.requests.push({ url, method: init?.method, init })
    return handler(url, init, calls)
  }
  return Promise.resolve(run(calls)).finally(() => { globalThis.fetch = previous })
}

const tick = () => new Promise((resolve) => { setTimeout(resolve, 0) })

test('registers the composer driver and the Plugins page card when active', async () => {
  const plugin = loadFactory()
  assert.deepEqual(plugin.inject, ['slots', 'locale'])
  const { ctx, calls } = makeCtx()
  await withFetch({ yielded: false }, async (fetchCalls) => {
    plugin.apply(ctx)
    await tick()
    assert.equal(calls.registered.length, 2)
    assert.deepEqual(calls.registered.map((entry) => entry.name).sort(), ['conversation.input.dock', 'plugins.item'])
    assert.equal(calls.registered.find((entry) => entry.name === 'conversation.input.dock').id, 'xlink-prompt-suggestion')
    assert.equal(calls.registered.find((entry) => entry.name === 'plugins.item').id, 'prompt-suggestion')
    assert.equal(calls.disposed, 0)
    assert.equal(fetchCalls.count, 1)
  })
})

test('does not mistake its own driver and Plugins page card for an official suggestion feature', async () => {
  const plugin = loadFactory()
  const snapshot = [
    { type: 'slot', name: 'plugins.item', occupants: [{ id: 'prompt-suggestion', active: true }, { id: 'shell', active: true }], children: [] },
    { type: 'slot', name: 'conversation.input.dock', occupants: [{ id: 'xlink-prompt-suggestion', active: true }], children: [] },
  ]
  const { ctx, calls } = makeCtx({ snapshot })
  await withFetch({ yielded: false }, async () => {
    plugin.apply(ctx)
    await tick()
    calls.events['slots/changed']?.()
    await new Promise((resolve) => { setTimeout(resolve, 150) })
    assert.equal(calls.registered.length, 2)
    assert.equal(calls.disposed, 0)
  })
})

test('yields immediately when the live slots already expose an official suggestion feature', async () => {
  const plugin = loadFactory()
  const { ctx, calls } = makeCtx({ snapshot: [{ type: 'slot', name: 'conversation.input.suggestion', occupants: [], children: [] }] })
  await withFetch({ yielded: false }, async () => {
    plugin.apply(ctx)
    await tick()
    assert.equal(calls.registered.length, 0)
    assert.equal(calls.disposed, 0)
  })
})

test('yields immediately when an official client service exists', async () => {
  const plugin = loadFactory()
  const { ctx, calls } = makeCtx({ services: { promptSuggestions: { active: true } } })
  await withFetch({ yielded: false }, async () => {
    plugin.apply(ctx)
    await tick()
    assert.equal(calls.registered.length, 0)
  })
})

test('unregisters the driver and settings card when the Host reports yield', async () => {
  const plugin = loadFactory()
  const { ctx, calls } = makeCtx()
  await withFetch({ yielded: true, reason: 'official plugin x' }, async () => {
    plugin.apply(ctx)
    await tick()
    assert.equal(calls.registered.length, 2)
    assert.equal(calls.disposed, 2)
  })
})

test('yields later when an official slot appears at runtime', async () => {
  const plugin = loadFactory()
  const snapshot = []
  const { ctx, calls } = makeCtx({ snapshot })
  await withFetch({ yielded: false }, async () => {
    plugin.apply(ctx)
    await tick()
    assert.equal(calls.disposed, 0)
    snapshot.push({ type: 'slot', name: 'conversation.input.suggestion', occupants: [], children: [] })
    assert.equal(typeof calls.events['slots/changed'], 'function')
    calls.events['slots/changed']()
    await new Promise((resolve) => { setTimeout(resolve, 150) })
    assert.equal(calls.disposed, 2)
  })
})

test('迟到的 lastError 会清掉已生成的建议', async () => {
  const plugin = loadFactory()
  const { ctx, calls } = makeCtx()
  const harness = createRenderHarness()
  let resolvePost
  await withFetchMock((url, init) => {
    if (init?.method === 'GET') return { ok: true, status: 200, async json() { return { yielded: false } } }
    return new Promise((resolve) => {
      resolvePost = () => resolve({ ok: true, status: 200, async json() { return { suggestion: '旧建议', yielded: false } } })
    })
  }, async (fetched) => {
    plugin.apply(ctx)
    await tick()
    const driver = calls.components.find((entry) => entry.options.name === 'conversation.input.dock').component
    let sessionState = { running: true, blank: false, lastAgentError: null }
    const useSession = (selector) => selector(sessionState)
    harness.render(driver, { sessionId: 's-late', useSession })
    sessionState = { running: false, blank: false, lastAgentError: null }
    harness.render(driver, { sessionId: 's-late', useSession })
    await tick()
    assert.equal(fetched.requests.filter((entry) => entry.method === 'POST').length, 1)
    resolvePost()
    await tick()
    await tick()
    const placeholderText = () => calls.components
      .filter((entry) => entry.options.name === 'conversation.input.placeholder')
      .at(-1)?.options.select({ sessionId: 's-late' })?.text
    assert.equal(placeholderText(), '旧建议')
    sessionState = { running: false, blank: false, lastAgentError: new Error('late failure') }
    harness.render(driver, { sessionId: 's-late', useSession })
    assert.equal(placeholderText(), undefined, '迟到的错误必须清掉旧建议')
  })
  harness.unmount()
})

test('驱动仅拦截新错误，接力续跑后由宿主确认本轮是否完成', async () => {
  async function runCase({ nextState, reply, previousError = null }) {
    const plugin = loadFactory()
    const { ctx, calls } = makeCtx()
    const harness = createRenderHarness()
    let posts = 0
    return withFetchMock((url, init) => {
      if (init?.method === 'GET') return { ok: true, status: 200, async json() { return { yielded: false } } }
      posts += 1
      return { ok: true, status: 200, async json() { return { suggestion: reply, yielded: false } } }
    }, async () => {
      plugin.apply(ctx)
      await tick()
      const driver = calls.components.find((entry) => entry.options.name === 'conversation.input.dock').component
      let sessionState = { running: true, blank: false, lastAgentError: previousError }
      const useSession = (selector) => selector(sessionState)
      harness.render(driver, { sessionId: 's-state', useSession })
      sessionState = nextState
      harness.render(driver, { sessionId: 's-state', useSession })
      await tick()
      await tick()
      const text = calls.components
        .filter((entry) => entry.options.name === 'conversation.input.placeholder')
        .at(-1)?.options.select({ sessionId: 's-state' })?.text
      harness.unmount()
      return { posts, text }
    })
  }
  const completed = await runCase({ nextState: { running: false, blank: false, lastAgentError: null }, reply: '完成建议' })
  assert.equal(completed.posts, 1)
  assert.equal(completed.text, '完成建议')
  // 取消：客户端拿不到 aborted 原因，仍向宿主请求一次；宿主对 aborted 回合返回空建议不落地。
  const cancelled = await runCase({ nextState: { running: false, blank: false, lastAgentError: null }, reply: '' })
  assert.equal(cancelled.posts, 1)
  assert.equal(cancelled.text, undefined)
  // 带错：lastError 直接清空并跳过请求。
  const errored = await runCase({ nextState: { running: false, blank: false, lastAgentError: new Error('boom') }, reply: '不应出现' })
  assert.equal(errored.posts, 0)
  assert.equal(errored.text, undefined)
  const resumed = await runCase({
    previousError: 'QUOTA',
    nextState: { running: false, blank: false, lastAgentError: 'QUOTA' },
    reply: '接力完成',
  })
  assert.deepEqual(resumed, { posts: 1, text: '接力完成' })
})

test('GhostPlaceholder 捕获 keydown：仅普通 Tab 接受建议，Shift/isComposing 被忽略', async () => {
  const previousElement = globalThis.Element
  class FakeElement {
    constructor(contentEditable) { this.isContentEditable = contentEditable }
  }
  globalThis.Element = FakeElement
  const plugin = loadFactory()
  const { ctx, calls } = makeCtx()
  const driverHarness = createRenderHarness()
  try {
    await withFetchMock((url, init) => {
      if (init?.method === 'GET') return { ok: true, status: 200, async json() { return { yielded: false } } }
      return { ok: true, status: 200, async json() { return { suggestion: '旧建议', yielded: false } } }
    }, async () => {
      plugin.apply(ctx)
      await tick()
      const driver = calls.components.find((entry) => entry.options.name === 'conversation.input.dock').component
      let state = { running: true, blank: false, lastAgentError: null }
      const useSession = (selector) => selector(state)
      driverHarness.render(driver, { sessionId: 's-tab', useSession })
      state = { running: false, blank: false, lastAgentError: null }
      driverHarness.render(driver, { sessionId: 's-tab', useSession })
      await tick()
      await tick()
      const placeholder = calls.components.find((entry) => entry.options.name === 'conversation.input.placeholder')
      assert.ok(placeholder, '生成建议后应注册 placeholder')
      const placeholderHarness = createRenderHarness()
      const drafted = []
      placeholderHarness.render(placeholder.component, {
        sessionId: 's-tab',
        matched: { text: '旧建议' },
        inputActions: { setDraft: (text) => drafted.push(text) },
      })
      const refs = placeholderHarness.getRefs()
      const target = new FakeElement(true)
      const scroll = {}
      target.closest = (selector) => (selector === '[data-input-scroll]' ? scroll : null)
      const content = { contains: (node) => node === target || node === scroll }
      refs[0].current = { closest: (selector) => (selector === '[data-conversation-content]' ? content : null) }
      const makeEvent = (overrides = {}) => ({
        key: 'Tab',
        target,
        ...overrides,
        prevented: false,
        stopped: false,
        preventDefault() { this.prevented = true },
        stopPropagation() { this.stopped = true },
      })
      const composed = makeEvent({ isComposing: true })
      plugin.window.dispatch('keydown', composed)
      const shifted = makeEvent({ shiftKey: true })
      plugin.window.dispatch('keydown', shifted)
      assert.deepEqual(drafted, [], 'Shift / 输入法组词中的 Tab 不得接受建议')
      const tab = makeEvent()
      plugin.window.dispatch('keydown', tab)
      assert.deepEqual(drafted, ['旧建议'])
      assert.equal(tab.prevented, true)
      assert.equal(tab.stopped, true)
      assert.equal(calls.components
        .filter((entry) => entry.options.name === 'conversation.input.placeholder')
        .at(-1)?.options.select({ sessionId: 's-tab' }), null, '接受后建议被消费')
      placeholderHarness.unmount()
    })
  } finally {
    driverHarness.unmount()
    globalThis.Element = previousElement
  }
})

test('store.generate 连续触发时旧慢响应不覆盖新建议', async () => {
  const plugin = loadFactory()
  const { ctx, calls } = makeCtx()
  const harness = createRenderHarness()
  const pending = []
  try {
    await withFetchMock((url, init) => {
      if (init?.method === 'GET') return { ok: true, status: 200, async json() { return { yielded: false } } }
      return new Promise((resolve) => { pending.push({ resolve, signal: init?.signal }) })
    }, async () => {
      plugin.apply(ctx)
      await tick()
      const driver = calls.components.find((entry) => entry.options.name === 'conversation.input.dock').component
      let state = { running: true, blank: false, lastAgentError: null }
      const useSession = (selector) => selector(state)
      harness.render(driver, { sessionId: 's-race', useSession })
      state = { running: false, blank: false, lastAgentError: null }
      harness.render(driver, { sessionId: 's-race', useSession })
      await tick()
      assert.equal(pending.length, 1)
      state = { running: true, blank: false, lastAgentError: null }
      harness.render(driver, { sessionId: 's-race', useSession })
      state = { running: false, blank: false, lastAgentError: null }
      harness.render(driver, { sessionId: 's-race', useSession })
      await tick()
      assert.equal(pending.length, 2, '第二次生成应发起新请求')
      assert.equal(pending[0].signal.aborted, true, '旧请求应被 abort')
      pending[1].resolve({ ok: true, status: 200, async json() { return { suggestion: '新建议', yielded: false } } })
      await tick()
      await tick()
      const current = () => calls.components
        .filter((entry) => entry.options.name === 'conversation.input.placeholder')
        .at(-1)?.options.select({ sessionId: 's-race' })?.text
      assert.equal(current(), '新建议')
      pending[0].resolve({ ok: true, status: 200, async json() { return { suggestion: '旧建议', yielded: false } } })
      await tick()
      await tick()
      assert.equal(current(), '新建议', '旧慢响应不得覆盖新建议')
    })
  } finally {
    harness.unmount()
  }
})
