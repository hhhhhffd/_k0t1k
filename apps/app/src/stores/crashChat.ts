import { defineStore } from 'pinia'
import { reactive } from 'vue'
import { prepareCrashChat, sendCrashChat, type CrashFile, type CrashFileKind, type CrashTurn } from '../api/crashChat'
import type { AiSettings } from '../api/types'
import { errorMessage } from '../utils/format'
import { useChatSessionsStore } from './chatSessions'

interface Runtime {
  exitStatus: string; files: CrashFile[] | null; loading: boolean; fileError: string
  pending: (CrashTurn & { attachments: CrashFile[] }) | null; nextDraft: string; sendError: string; failedQuestion: string
  sentFiles: Map<number, CrashFile[]>
}

// Stay within the native chat budget. Keep complete question/answer pairs. Past attachments
// are deliberately not serialized into history: removing a log takes it out of the next request.
const encoder = new TextEncoder()
function excerpt(content: string) {
  const limit = 16 * 1024, bytes = encoder.encode(content)
  if (bytes.length <= limit) return { content, length: bytes.length }
  const marker = '\n[… omitted …]\n'
  const half = Math.floor((limit - encoder.encode(marker).length) / 2)
  let end = half, start = bytes.length - half
  while ((bytes[end]! & 0xc0) === 0x80) end--
  while ((bytes[start]! & 0xc0) === 0x80) start++
  const decoder = new TextDecoder()
  return { content: decoder.decode(bytes.subarray(0, end)) + marker + decoder.decode(bytes.subarray(start)), length: limit }
}
export function historyFor(messages: readonly CrashTurn[], question: string) {
  const turns: CrashTurn[] = []
  let bytes = encoder.encode(question).length, trimmed = false
  for (let i = messages.length - 2; i >= 0 && turns.length < 40; i -= 2) {
    const user = messages[i]!, assistant = messages[i + 1]!
    const a = excerpt(user.content), b = excerpt(assistant.content)
    if (bytes + a.length + b.length > 128 * 1024) break
    trimmed ||= a.content !== user.content || b.content !== assistant.content
    turns.unshift({ role: 'user', content: a.content }, { role: 'assistant', content: b.content })
    bytes += a.length + b.length
  }
  return { turns, trimmed: trimmed || turns.length < messages.length }
}

// File bodies, in-flight operations and previews are local to one open conversation. Only the
// transcript and attachment names go into durable session storage, never raw log copies.
export const useCrashChatStore = defineStore('crashChat', () => {
  const sessions = useChatSessionsStore()
  const runtime = reactive(new Map<string, Runtime>())
  function thread(id: string): Runtime {
    if (!runtime.has(id)) runtime.set(id, { exitStatus: '', files: null, loading: false, fileError: '', pending: null, nextDraft: '', sendError: '', failedQuestion: '', sentFiles: new Map() })
    return runtime.get(id)!
  }
  function kinds(id: string) { return sessions.record(id).data.selected ?? thread(id).files?.map(f => f.kind) ?? [] }
  function toggle(id: string, kind: CrashFileKind) {
    const selected = kinds(id)
    sessions.patch(id, { selected: selected.includes(kind) ? selected.filter(k => k !== kind) : [...selected, kind] })
  }
  function draft(id: string) { const chat = thread(id); return chat.pending ? chat.nextDraft : sessions.record(id).data.draft }
  function edit(id: string, text: string) {
    const chat = thread(id)
    if (chat.pending) chat.nextDraft = text
    sessions.patch(id, { draft: text })
  }
  async function prepare(id: string) {
    const record = sessions.record(id), chat = thread(id)
    if (chat.loading || chat.pending || !record.source) return
    if (!record.sourceAvailable) { chat.files = []; return }
    chat.loading = true; chat.fileError = ''
    try {
      const preview = await prepareCrashChat(record.source)
      if (preview.source !== record.source) throw new Error('Crash attachment source changed')
      chat.files = preview.files; chat.exitStatus = preview.exitStatus
    } catch (e) { chat.fileError = errorMessage(e) }
    finally { chat.loading = false }
  }
  async function send(id: string, settings: AiSettings, question: string, language: 'ru' | 'en') {
    const record = sessions.record(id), chat = thread(id)
    if (!record.source || !settings.configured || !question || chat.pending || chat.loading) return
    const files = record.sourceAvailable ? chat.files?.filter(f => kinds(id).includes(f.kind)) ?? [] : []
    if (files.length && chat.fileError) return
    const history = historyFor(record.data.messages, question).turns
    chat.nextDraft = record.data.draft.trim() === question ? '' : record.data.draft
    chat.pending = { role: 'user', content: question, attachments: files }; chat.sendError = ''; chat.failedQuestion = ''
    let reply: string
    try {
      // Preserve the question before networking. A restart never silently replays it.
      if (!record.data.draft) sessions.patch(id, { draft: question })
      await sessions.flush(id)
      reply = await sendCrashChat(record.source, files, history, question, settings.destination, settings.model, language)
    } catch (e) {
      chat.sendError = errorMessage(e); chat.failedQuestion = question; chat.pending = null
      if (!record.data.draft) sessions.patch(id, { draft: question })
      return
    }
    const user = { role: 'user' as const, content: question, attachments: files.map(({kind, name}) => ({kind, name})) }
    if (files.length) chat.sentFiles.set(record.data.messages.length, files)
    sessions.patch(id, { messages: [...record.data.messages, user, { role: 'assistant', content: reply }], draft: chat.nextDraft }, question)
    chat.pending = null
    // A failed disk write is not a failed model call: retry saving, not sending.
    await sessions.flush(id).catch(() => { /* the session error banner retains the unsaved response */ })
  }
  return { thread, kinds, toggle, draft, edit, prepare, send, busy: (id: string) => !!runtime.get(id)?.pending, forget: (id: string) => runtime.delete(id) }
})
