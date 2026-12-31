/**
 * Prompt suggestions (Client half).
 *
 * After each completed turn the Host endpoint asks the conversation's model for one
 * suggested next user message. The suggestion is shown faintly inside the empty
 * composer through the built-in placeholder slot; Tab copies it into the draft and
 * never submits. Fail-open: no suggestion on any error.
 *
 * Smart yield: the plugin stays dormant (no UI, no requests) whenever an official
 * suggestion capability is detected in the running DSH, or the Host reports that
 * the runtime is not the verified DSH version.
 */
window.__ModuleLoader__.load({
  id: 'xlink-prompt-suggestion',
  factory(require) {
    const React = require('react')
    const h = React.createElement
    const { useEffect, useRef, useState } = React
    const SELF_ID = 'xlink-prompt-suggestion'
    const SELF_IDS = new Set(['xlink-prompt-suggestion', 'prompt-suggestion'])
    const NS = 'xlinkPromptSuggestion'
    const ROUTE = '/api/xlink-prompt-suggestion'
    const SETTINGS_ROUTE = '/api/xlink-prompt-suggestion/settings'
    const MAX_SUGGESTION_CHARS = 200
    const MAX_STORED = 100
    const EN = {
      hint: 'Press Tab to put this suggestion into the input; edit or send it yourself',
      settingsTitle: 'Prompt suggestions',
      settingsSummary: 'Suggests your next message inside the empty composer; press Tab to fill it in. Uses the current conversation model unless another configured model is chosen.',
      modelLabel: 'Suggestion model',
      followCurrent: 'Follow the current conversation model (default)',
      loading: 'Loading configured models…',
      loadFailed: 'Could not load configured models',
      saveFailed: 'Could not save the model choice',
      saved: 'Saved',
    }
    const ZH = {
      hint: '按 Tab 把这条建议填入输入框，由你修改或发送',
      settingsTitle: '对话建议',
      settingsSummary: '每轮回复后在空输入框里显示下一条消息建议，按 Tab 填入；默认跟随当前对话模型，也可指定已配置的模型。',
      modelLabel: '建议生成模型',
      followCurrent: '跟随当前对话模型（默认）',
      loading: '正在读取已配置模型…',
      loadFailed: '读取已配置模型失败',
      saveFailed: '保存模型选择失败',
      saved: '已保存',
    }
    const SETTINGS_CSS = `
      .xps-settings { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; font-size: 12px; color: var(--dsw-alias-label-primary); }
      .xps-settings-label { color: var(--dsw-alias-label-secondary); }
      .xps-select { max-width: 360px; padding: 4px 8px; border: 1px solid var(--dsw-alias-border-l2); border-radius: 6px; background: var(--dsw-alias-bg-layer-2); color: var(--dsw-alias-label-primary); font-size: 12px; line-height: 1.4; }
      .xps-select:disabled { opacity: 0.6; }
      .xps-settings-status { color: var(--dsw-alias-label-secondary); }
      .xps-settings-status[data-error="true"] { color: var(--dsw-alias-state-error-primary); }
    `
    const OFFICIAL_PATTERN = /suggest|ghost|autocomplete|tab-?complete|next-?(?:prompt|message)|follow-?up/i
    const OFFICIAL_SERVICES = ['promptSuggestions', 'promptSuggestion', 'composerSuggestions', 'inputSuggestions', 'ghostSuggestions']
    // Let the suggestion occupy flow height inside the input scrollport so long text wraps in full and pushes the card taller.
    const GHOST_CSS = [
      '[data-composer-placeholder]:has([data-xlink-prompt-suggestion]) {',
      '  position: static !important;',
      '  inset: auto !important;',
      '  display: block !important;',
      '  margin: -32px 0 0 !important;',
      '  padding: 0 8px 4px 14px !important;',
      '  white-space: normal !important;',
      '  overflow: visible !important;',
      '  text-overflow: clip !important;',
      '  -webkit-line-clamp: unset !important;',
      '  line-clamp: unset !important;',
      '  -webkit-box-orient: initial !important;',
      '  word-break: break-word;',
      '  overflow-wrap: anywhere;',
      '  pointer-events: none !important;',
      '  user-select: none !important;',
      '}',
      '[data-conversation-content][data-content-phase="blank"] [data-composer-placeholder]:has([data-xlink-prompt-suggestion]) { margin-top: -48px !important; }',
      '[data-xlink-prompt-suggestion] { display: inline; }',
      '[data-xlink-prompt-suggestion] .xps-ghost-tab {',
      '  display: inline-block;',
      '  margin-left: 6px;',
      '  padding: 0 5px;',
      '  border: 1px solid var(--dsw-alias-border-l2);',
      '  border-bottom-width: 2px;',
      '  border-radius: 5px;',
      '  background: var(--dsw-alias-bg-layer-2);',
      '  color: var(--dsw-alias-label-secondary);',
      '  font-size: 11px;',
      '  line-height: 1.4;',
      '  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;',
      '}',
      '',
    ].join('\n')

    function cleanSuggestion(raw) {
      if (typeof raw !== 'string') return ''
      const text = raw.trim()
      if (!text) return ''
      return text.length > MAX_SUGGESTION_CHARS ? text.slice(0, MAX_SUGGESTION_CHARS) : text
    }

    function createYieldStore() {
      const state = { yielded: false, reason: '', listeners: new Set() }
      return {
        subscribe(listener) {
          state.listeners.add(listener)
          return () => { state.listeners.delete(listener) }
        },
        get() {
          return state.yielded
        },
        reason() {
          return state.reason
        },
        set(yielded, reason) {
          if (state.yielded === yielded && state.reason === reason) return
          state.yielded = yielded
          state.reason = reason
          for (const listener of [...state.listeners]) {
            try { listener() } catch { /* 订阅者异常不影响退避状态 */ }
          }
        },
      }
    }

    function createStore() {
      const values = new Map()
      const pending = new Map()
      const listeners = new Set()
      const emit = () => {
        for (const listener of [...listeners]) {
          try { listener() } catch { /* 订阅者异常不打断其他订阅者 */ }
        }
      }
      const request = (...args) => {
        const fetchImpl = globalThis.fetch
        if (typeof fetchImpl !== 'function') throw new Error('fetch unavailable')
        return fetchImpl.apply(globalThis, args)
      }
      return {
        subscribe(listener) {
          listeners.add(listener)
          return () => { listeners.delete(listener) }
        },
        get(sessionId) {
          return values.get(sessionId)
        },
        hasValues() {
          return values.size > 0
        },
        clear(sessionId) {
          const controller = pending.get(sessionId)
          if (controller) {
            pending.delete(sessionId)
            controller.abort()
          }
          if (values.delete(sessionId)) emit()
        },
        clearAll() {
          for (const controller of pending.values()) controller.abort()
          pending.clear()
          if (values.size > 0) {
            values.clear()
            emit()
          }
        },
        accept(sessionId) {
          if (values.delete(sessionId)) emit()
        },
        async generate(sessionId) {
          const previous = pending.get(sessionId)
          if (previous) previous.abort()
          const controller = new AbortController()
          pending.set(sessionId, controller)
          try {
            const response = await request(ROUTE, {
              method: 'POST',
              credentials: 'same-origin',
              headers: { 'content-type': 'application/json' },
              body: JSON.stringify({ sessionId }),
              signal: controller.signal,
            })
            if (!response || !response.ok || pending.get(sessionId) !== controller) return undefined
            const data = await response.json().catch(() => null)
            if (controller.signal.aborted || pending.get(sessionId) !== controller) return undefined
            pending.delete(sessionId)
            if (data?.yielded === true) return { yielded: true, reason: typeof data.reason === 'string' ? data.reason : '' }
            const suggestion = cleanSuggestion(data?.suggestion)
            if (!suggestion) return undefined
            values.set(sessionId, suggestion)
            if (values.size > MAX_STORED) values.delete(values.keys().next().value)
            emit()
            return undefined
          } catch {
            if (pending.get(sessionId) === controller) pending.delete(sessionId)
            return undefined
          }
        },
      }
    }

    const store = createStore()
    const yieldStore = createYieldStore()

    return {
      inject: ['slots', 'locale'],
      apply(ctx) {
        ctx.effect(() => ctx.locale.register(NS, { en: EN, zh: ZH }))
        const t = ctx.locale.bind(NS)

        // Renders the suggestion inside the built-in empty-editor placeholder (faint caption style).
        function GhostPlaceholder(props) {
          const { sessionId, inputActions, matched } = props
          const text = typeof matched?.text === 'string' ? matched.text : ''
          const rootRef = useRef(null)
          useEffect(() => {
            if (!text) return undefined
            const onKeyDown = (event) => {
              if (event.key !== 'Tab' || event.shiftKey || event.ctrlKey || event.altKey || event.metaKey || event.isComposing) return
              const root = rootRef.current
              const content = root?.closest('[data-conversation-content]')
              if (!root || !content) return
              const target = event.target
              if (!(target instanceof Element) || !content.contains(target)) return
              if (!target.isContentEditable) return
              const scroll = target.closest('[data-input-scroll]')
              if (!scroll || !content.contains(scroll)) return
              event.preventDefault()
              event.stopPropagation()
              inputActions.setDraft(text)
              store.accept(sessionId)
            }
            window.addEventListener('keydown', onKeyDown, true)
            return () => window.removeEventListener('keydown', onKeyDown, true)
          }, [text, sessionId, inputActions])
          if (!text) return null
          return h(
            React.Fragment,
            null,
            h('style', null, GHOST_CSS),
            h(
              'span',
              {
                ref: rootRef,
                'data-xlink-prompt-suggestion': sessionId,
              },
              text,
              h('kbd', { className: 'xps-ghost-tab' }, 'Tab'),
            ),
          )
        }

        async function fetchSettings() {
          const response = await fetch(SETTINGS_ROUTE, { method: 'GET', credentials: 'same-origin', headers: { accept: 'application/json' } })
          if (!response || !response.ok) throw new Error('settings request failed')
          const data = await response.json()
          return {
            model: data?.model && typeof data.model.provider === 'string' && typeof data.model.model === 'string' ? data.model : null,
            groups: Array.isArray(data?.groups) ? data.groups : [],
          }
        }

        // DSH Plugins page entry: choose whether suggestions use the conversation's current model or a configured model.
        function PromptSuggestionSettings(props) {
          const view = props?.view
          const [state, setState] = useState({ status: 'loading', model: null, groups: [], saving: false, saved: false, error: '' })
          useEffect(() => {
            if (view !== 'page') return undefined
            let cancelled = false
            fetchSettings().then((data) => {
              if (cancelled) return
              setState((current) => ({ ...current, status: 'ready', model: data.model, groups: data.groups, error: '' }))
            }).catch(() => {
              if (cancelled) return
              setState((current) => ({ ...current, status: 'error', error: t('loadFailed') }))
            })
            return () => { cancelled = true }
          }, [view])
          if (view === 'summary') return h('span', null, t('settingsSummary'))
          const currentValue = state.model ? JSON.stringify([state.model.provider, state.model.model]) : 'follow'
          const onChange = async (event) => {
            const raw = event.target.value
            let next = null
            if (raw !== 'follow') {
              try {
                const parsed = JSON.parse(raw)
                if (Array.isArray(parsed) && typeof parsed[0] === 'string' && typeof parsed[1] === 'string') next = { provider: parsed[0], model: parsed[1] }
              } catch { /* 非法选项按跟随处理 */ }
            }
            setState((current) => ({ ...current, saving: true, saved: false, error: '' }))
            let saved = false
            try {
              const response = await fetch(SETTINGS_ROUTE, {
                method: 'POST',
                credentials: 'same-origin',
                headers: { 'content-type': 'application/json' },
                body: JSON.stringify({ model: next }),
              })
              const data = await response.json().catch(() => null)
              if (data?.ok === true) saved = true
            } catch { /* 写配置可能重启宿主插件；下面回读确认 */ }
            if (!saved) {
              try {
                const data = await fetchSettings()
                saved = next === null
                  ? data.model === null
                  : Boolean(data.model && data.model.provider === next.provider && data.model.model === next.model)
                if (saved) {
                  setState((current) => ({ ...current, model: data.model, groups: data.groups, saving: false, saved: true, error: '' }))
                  return
                }
              } catch { /* fall through to the error state */ }
            }
            if (!saved) {
              setState((current) => ({ ...current, saving: false, saved: false, error: t('saveFailed') }))
              return
            }
            setState((current) => ({ ...current, model: next, saving: false, saved: true, error: '' }))
          }
          const options = [h('option', { value: 'follow', key: 'follow' }, t('followCurrent'))]
          const known = new Set()
          for (const group of state.groups) {
            const children = (group.models ?? []).map((model) => {
              const value = JSON.stringify([group.id, model.id])
              known.add(value)
              return h('option', { value, key: `${group.id}/${model.id}` }, `${model.name || model.id} · ${group.name || group.id}`)
            })
            if (children.length > 0) options.push(h('optgroup', { label: group.name || group.id, key: group.id }, children))
          }
          if (state.model && !known.has(currentValue)) {
            options.push(h('option', { value: currentValue, key: currentValue }, `${state.model.model} · ${state.model.provider}`))
          }
          const statusText = state.error || (state.saving ? '' : state.saved ? t('saved') : state.status === 'loading' ? t('loading') : '')
          return h(
            'div',
            { className: 'xps-settings', 'data-xlink-prompt-suggestion-settings': '' },
            h('style', null, SETTINGS_CSS),
            h('label', { className: 'xps-settings-label', htmlFor: 'xps-model-select' }, t('modelLabel')),
            h('select', {
              id: 'xps-model-select',
              className: 'xps-select',
              value: currentValue,
              disabled: state.status !== 'ready' || state.saving,
              onChange,
            }, options),
            statusText ? h('span', { className: 'xps-settings-status', 'data-error': state.error ? 'true' : 'false', role: state.error ? 'alert' : 'status' }, statusText) : null,
          )
        }

        // Always mounted while active; watches turn completion so the suggestion is generated once per turn.
        function SuggestionDriver(props) {
          const { sessionId, useSession } = props
          const running = useSession((state) => state.running)
          const blank = useSession((state) => state.blank)
          const lastError = useSession((state) => state.lastAgentError)
          const previous = useRef({ sessionId, running })
          useEffect(() => {
            const prev = previous.current
            previous.current = { sessionId, running }
            if (running) {
              store.clear(sessionId)
              return
            }
            if (prev.sessionId === sessionId && prev.running && !blank && !lastError) {
              store.generate(sessionId).then((result) => {
                if (result?.yielded === true) setHostYield(true, result.reason)
              })
            }
          }, [sessionId, running, blank, lastError])
          return null
        }

        let disposed = false
        let driverDispose
        let settingsDispose
        let placeholderDispose
        let hostReason = ''
        let localReason = ''

        function officialLocalReason() {
          for (const serviceName of OFFICIAL_SERVICES) {
            try {
              if (ctx.get(serviceName)) return `official service ${serviceName}`
            } catch { /* 查询未知服务失败不算命中 */ }
          }
          let trees
          try {
            trees = ctx.slots.snapshot()
          } catch {
            return ''
          }
          const visit = (node) => {
            if (!node) return ''
            const name = typeof node.name === 'string' ? node.name : ''
            if (name && !SELF_IDS.has(name) && OFFICIAL_PATTERN.test(name)) return `official slot ${name}`
            for (const occupant of node.occupants ?? []) {
              if (!occupant) continue
              const id = typeof occupant.id === 'string' ? occupant.id : ''
              const key = typeof occupant.key === 'string' ? occupant.key : ''
              if (SELF_IDS.has(id)) continue
              const label = `${id} ${key}`.trim()
              if (label && OFFICIAL_PATTERN.test(label)) return `official entry ${label}`
              const registrant = typeof occupant.registrant === 'string' ? occupant.registrant : ''
              if (registrant.startsWith('@deepseek-ai/') && OFFICIAL_PATTERN.test(registrant)) return `official registrant ${registrant}`
            }
            for (const child of node.children ?? []) {
              const hit = visit(child)
              if (hit) return hit
            }
            return ''
          }
          for (const tree of trees ?? []) {
            const hit = visit(tree)
            if (hit) return hit
          }
          return ''
        }

        // The placeholder chain is re-registered whenever the suggestion store changes: the slot
        // mutation is what re-renders the empty editor so the selector picks up the new suggestion.
        function syncPlaceholder() {
          if (placeholderDispose) {
            const dispose = placeholderDispose
            placeholderDispose = undefined
            try { dispose() } catch { /* ignore */ }
          }
          if (disposed || yieldStore.get() || !store.hasValues()) return
          placeholderDispose = ctx.slots.inject('conversation.input.placeholder', () => ctx.slots.register({
            name: 'conversation.input.placeholder',
            select: (owner) => {
              const text = owner && typeof owner.sessionId === 'string' ? store.get(owner.sessionId) : undefined
              return text ? { text } : null
            },
          }, GhostPlaceholder))
        }

        function syncDriver() {
          if (disposed) return
          const shouldRegister = !yieldStore.get()
          if (shouldRegister && !driverDispose) {
            driverDispose = ctx.slots.inject('conversation.input.dock', () => ctx.slots.register({
              name: 'conversation.input.dock',
              id: SELF_ID,
              order: 35,
            }, SuggestionDriver))
            settingsDispose = ctx.slots.inject('plugins.item', () => ctx.slots.register({
              name: 'plugins.item',
              id: 'prompt-suggestion',
              order: 60,
              label: () => t('settingsTitle'),
            }, PromptSuggestionSettings))
          } else if (!shouldRegister) {
            for (const key of ['driverDispose', 'settingsDispose']) {
              const dispose = key === 'driverDispose' ? driverDispose : settingsDispose
              if (key === 'driverDispose') driverDispose = undefined
              else settingsDispose = undefined
              if (dispose) { try { dispose() } catch { /* 退避卸载失败不影响官方功能 */ } }
            }
          }
          syncPlaceholder()
        }

        function recomputeYield() {
          const reason = localReason || hostReason
          yieldStore.set(Boolean(reason), reason)
          if (reason) store.clearAll()
          syncDriver()
        }

        function setHostYield(yielded, reason) {
          const next = yielded ? (typeof reason === 'string' && reason ? reason : 'official capability') : ''
          if (hostReason === next) return
          hostReason = next
          recomputeYield()
        }

        localReason = officialLocalReason()
        recomputeYield()

        ctx.effect(() => {
          const unsubscribe = store.subscribe(syncPlaceholder)
          let timer
          const refreshLocal = () => {
            clearTimeout(timer)
            timer = setTimeout(() => {
              if (disposed) return
              const next = officialLocalReason()
              if (next === localReason) return
              localReason = next
              recomputeYield()
            }, 100)
          }
          let off = () => {}
          try { off = ctx.on('slots/changed', refreshLocal) } catch { /* 事件不可用时仅保留初始化探测 */ }
          const checkHost = async () => {
            try {
              const response = await fetch(ROUTE, { method: 'GET', credentials: 'same-origin', headers: { accept: 'application/json' } })
              if (!response || !response.ok || disposed) return
              const data = await response.json().catch(() => null)
              if (disposed) return
              setHostYield(data?.yielded === true, data.reason)
            } catch { /* 探测失败按非退避处理，POST 时 Host 会再次判定 */ }
          }
          void checkHost()
          return () => {
            disposed = true
            clearTimeout(timer)
            unsubscribe()
            try { off() } catch { /* ignore */ }
            for (const dispose of [driverDispose, settingsDispose, placeholderDispose]) {
              if (typeof dispose === 'function') { try { dispose() } catch { /* ignore */ } }
            }
            driverDispose = undefined
            settingsDispose = undefined
            placeholderDispose = undefined
          }
        })
      },
    }
  },
})