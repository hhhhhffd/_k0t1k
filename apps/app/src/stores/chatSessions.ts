import { defineStore } from 'pinia'
import { computed, reactive, ref } from 'vue'
import { chatSessions, type ChatSession, type SessionData, type SessionSummary } from '../api/chatSessions'
import { errorMessage } from '../utils/format'

const LAST = 'k0t1k.lastChatSession'
export const validSessionId = (id: unknown): id is string => typeof id === 'string' && /^[a-f\d]{8}-[a-f\d]{4}-4[a-f\d]{3}-[89ab][a-f\d]{3}-[a-f\d]{12}$/.test(id)
export const crashKey = (key: unknown): string | null => typeof key === 'string' && /^(?:archive:[\w-]{1,80}|live:(?:0|[1-9]\d{0,19}))$/.test(key) ? key : null
export function shortTitle(text: string) { return [...text.trim().replace(/\s+/g, ' ')].slice(0, 72).join('') }
const defaultTitles = ['Новый чат', 'New chat']

export const useChatSessionsStore = defineStore('chatSessions', () => {
  const items = ref<SessionSummary[]>([])
  const listWarnings = ref<string[]>([])
  const records = reactive(new Map<string, ChatSession>())
  const dirty = reactive(new Set<string>())
  const failures = reactive(new Map<string, string>())
  const generation = new Map<string, number>()
  const writers = new Map<string, Promise<void>>()
  const openingCrash = new Map<string, Promise<ChatSession>>()
  const timers = new Map<string, ReturnType<typeof setTimeout>>()
  let listing: Promise<void> | undefined
  let listed = false
  const ordered = computed(() => [...items.value].sort((a, b) => b.updatedAt.localeCompare(a.updatedAt) || a.id.localeCompare(b.id)))

  function record(id: string) {
    const value = records.get(id)
    if (!value) throw new Error('Chat session is not open')
    return value
  }
  function updateSummary(s: SessionSummary) {
    const row: SessionSummary = { id: s.id, kind: s.kind, title: s.title, source: s.source, updatedAt: s.updatedAt }
    const index = items.value.findIndex(it => it.id === s.id)
    if (index < 0) items.value.push(row); else items.value[index] = row
  }
  async function list(refresh = false) {
    if (!listing && (!listed || refresh)) {
      listing = chatSessions.list().then(result => { items.value = result.sessions; listWarnings.value = result.errors; listed = true }).finally(() => { listing = undefined })
    }
    await listing
  }
  async function create(kind: SessionSummary['kind'], source: string | null, title: string) {
    await list()
    const value = await chatSessions.create(kind, source, title)
    records.set(value.id, value); updateSummary(value)
    return record(value.id)
  }
  async function load(id: string) {
    if (!records.has(id)) {
      const value = await chatSessions.load(id)
      if (!records.has(id)) { records.set(id, value); updateSummary(value) }
    }
    return record(id)
  }
  function forCrash(source: string, title: string) {
    const alreadyOpening = openingCrash.get(source)
    if (alreadyOpening) return alreadyOpening
    const promise = (async () => {
      await list()
      for (const row of ordered.value) {
        if (row.kind !== 'crash' || row.source !== source) continue
        const value = await load(row.id)
        // A native live session number can be reused after restart. Archive IDs are durable.
        if (value.sourceAvailable) return value
      }
      return create('crash', source, title)
    })().finally(() => openingCrash.delete(source))
    openingCrash.set(source, promise)
    return promise
  }
  function release(id: string) {
    if (dirty.has(id) || writers.has(id)) return
    records.delete(id); generation.delete(id)
  }
  function remembered() {
    try { const id = localStorage.getItem(LAST); return items.value.some(s => s.id === id) ? id : null }
    catch { return null } // Optional preference; records themselves live in the launcher data directory.
  }
  function remember(id: string) {
    try { localStorage.setItem(LAST, id) } catch (e) { console.warn('Cannot remember last chat session', e) }
  }
  function cancelTimer(id: string) { clearTimeout(timers.get(id)); timers.delete(id) }
  function changed(id: string) {
    generation.set(id, (generation.get(id) ?? 0) + 1); dirty.add(id)
    cancelTimer(id)
    timers.set(id, setTimeout(() => { void flush(id).catch(() => { /* failures is rendered in the sessions UI */ }) }, 160))
  }
  function patch(id: string, fields: Partial<SessionData>, suggestedTitle?: string) {
    const value = record(id)
    const title = suggestedTitle && defaultTitles.includes(value.title) ? shortTitle(suggestedTitle) : ''
    if (!title && Object.entries(fields).every(([key, next]) => value.data[key as keyof SessionData] === next)) return
    Object.assign(value.data, fields)
    if (title) { value.title = title; updateSummary(value) }
    changed(id)
  }
  async function flush(id: string): Promise<void> {
    cancelTimer(id)
    const running = writers.get(id)
    if (running) { await running; if (dirty.has(id)) await flush(id); return }
    if (!dirty.has(id)) return
    const write = (async () => {
      try {
        const s = record(id)
        while (dirty.has(id)) {
          const at = generation.get(id)
          // Snapshot before the asynchronous IPC, so a late acknowledgement never rewinds a draft.
          const data: SessionData = JSON.parse(JSON.stringify(s.data))
          const saved = await chatSessions.save(id, s.revision, data, s.title)
          s.revision = saved.revision; s.updatedAt = saved.updatedAt; updateSummary(s)
          if (generation.get(id) === at) dirty.delete(id)
        }
        failures.delete(id)
      } catch (e) { failures.set(id, errorMessage(e)); throw e }
    })()
    writers.set(id, write)
    try { await write } finally { writers.delete(id) }
  }
  async function rename(id: string, title: string) {
    const s = await load(id), trimmed = shortTitle(title)
    if (!trimmed || trimmed === s.title) return
    s.title = trimmed; updateSummary(s); changed(id); await flush(id)
  }
  async function remove(id: string) {
    const s = await load(id)
    await flush(id)
    await chatSessions.remove(id, s.revision)
    records.delete(id); failures.delete(id); generation.delete(id); dirty.delete(id); cancelTimer(id)
    items.value = items.value.filter(row => row.id !== id)
  }
  return { items, ordered, listWarnings, failures, dirty, record, list, load, create, forCrash, release, patch, flush, rename, remove, remember, remembered }
})
