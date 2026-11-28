import { defineStore } from 'pinia'
import { reactive, ref } from 'vue'
import { prepareCrashChat, sendCrashChat, type CrashFile, type CrashFileKind, type CrashTurn } from '../api/crashChat'
import type { AiSettings } from '../api/types'
import { errorMessage } from '../utils/format'

export interface CrashMessage extends CrashTurn { attachments?: CrashFile[] }
interface Thread {
  title: string; exitStatus: string; draft: string; messages: CrashMessage[]; pending: CrashMessage | null
  files: CrashFile[] | null; selected: CrashFileKind[]; loading: boolean; fileError: string; sendError: string; failedQuestion: string
}
export function crashKey(value: unknown): string | null {
  return typeof value === 'string' && /^(?:archive:[A-Za-z0-9_-]{1,80}|live:(?:0|[1-9]\d{0,19}))$/.test(value) ? value : null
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
export function historyFor(messages: readonly CrashMessage[], question: string) {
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

// Session-only, per crash. Never put log text, drafts or answers in router URLs or localStorage.
export const useCrashChatStore = defineStore('crashChat', () => {
  const threads = reactive(new Map<string, Thread>())
  const lastSource = ref<string | null>(null)
  function thread(source: string, title?: string): Thread {
    if (!threads.has(source)) threads.set(source, { title: '', exitStatus: '', draft: '', messages: [], pending: null, files: null, selected: [], loading: false, fileError: '', sendError: '', failedQuestion: '' })
    const chat = threads.get(source)!
    if (title) chat.title = title
    return chat
  }
  async function prepare(source: string) {
    const chat = thread(source)
    if (chat.loading || chat.pending) return
    chat.loading = true; chat.fileError = ''
    try {
      const preview = await prepareCrashChat(source)
      if (preview.source !== source) throw new Error('Crash attachment source changed')
      const available = preview.files.map(f => f.kind)
      chat.selected = chat.files === null ? available : chat.selected.filter(kind => available.includes(kind))
      chat.files = preview.files
      chat.exitStatus = preview.exitStatus
    } catch (e) { chat.fileError = errorMessage(e) }
    finally { chat.loading = false }
  }
  async function send(source: string, settings: AiSettings, question: string, language: 'ru' | 'en') {
    const chat = thread(source)
    if (!settings.configured || !question || chat.pending || chat.loading) return
    const files = chat.files?.filter(file => chat.selected.includes(file.kind)) ?? []
    if (files.length && chat.fileError) return
    const outgoing: CrashMessage = { role: 'user', content: question, attachments: files }
    const history = historyFor(chat.messages, question).turns
    const draft = chat.draft
    chat.pending = outgoing; chat.sendError = ''; chat.failedQuestion = ''
    if (draft.trim() === question) chat.draft = ''
    try {
      const reply = await sendCrashChat(source, files, history, question, settings.destination, settings.model, language)
      chat.messages.push(outgoing, { role: 'assistant', content: reply })
    } catch (e) {
      chat.sendError = errorMessage(e); chat.failedQuestion = question
      if (!chat.draft) chat.draft = question === draft.trim() ? draft : question
    } finally { chat.pending = null }
  }
  return { lastSource, thread, prepare, send }
})
