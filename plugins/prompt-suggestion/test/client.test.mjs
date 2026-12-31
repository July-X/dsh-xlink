import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, join } from 'node:path'

const here = dirname(fileURLToPath(import.meta.url))
const source = readFileSync(join(here, '..', 'client', 'client.js'), 'utf8')
const React = {
  createElement: (...args) => args,
  Fragment: Symbol('Fragment'),
  useEffect() {},
  useRef() {},
  useState(initial) { return [typeof initial === 'function' ? initial() : initial, () => {}] },
  useSyncExternalStore() { return undefined },
}
const fakeRequire = (name) => {
  if (name === 'react') return React
  throw new Error(`unexpected require ${name}`)
}

function loadFactory() {
  let definition
  const win = { __ModuleLoader__: { load(def) { definition = def } } }
  new Function('window', source)(win)
  assert.equal(definition.id, 'xlink-prompt-suggestion')
  return definition.factory(fakeRequire)
}

function makeCtx({ snapshot = [], services = {} } = {}) {
  const calls = { registered: [], disposed: 0, events: {}, fetchCalls: 0 }
  const ctx = {
    effect(fn) { return fn() },
    locale: { register() { return () => {} }, bind() { return (key) => key } },
    slots: {
      snapshot() { return snapshot },
      inject(key, callback) { return callback() },
      register(options, component) {
        calls.registered.push(options)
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
