import { call } from './commands'
import type { LoaderId } from './types'

export interface SessionSummary {
  id: string
  kind: 'workshop' | 'crash'
  source: string | null
  title: string
  updatedAt: string
}

export interface SessionListing {
  sessions: SessionSummary[]
  errors: string[]
}

export interface SessionTurn {
  role: 'user' | 'assistant'
  content: string
  attachments?: { kind: 'report' | 'log'; name: string }[]
}

export interface SessionData {
  draft: string
  messages: SessionTurn[]
  selected: ('report' | 'log')[] | null
  attachmentSource: string | null
  target: { minecraft: string; loader: LoaderId; loaderVersion: string } | null
}

export interface ChatSession extends SessionSummary {
  revision: number
  sourceAvailable: boolean
  data: SessionData
}

export const chatSessions = {
  list: (): Promise<SessionListing> => call('chat_session_list'),
  create: (kind: 'workshop' | 'crash', source: string | null, title: string): Promise<ChatSession> =>
    call('chat_session_create', { kind, source, title }),
  load: (id: string): Promise<ChatSession> => call('chat_session_load', { id }),
  save: (id: string, revision: number, data: SessionData, title: string): Promise<ChatSession> =>
    call('chat_session_save', { id, revision, data, title }),
  remove: (id: string, revision: number): Promise<void> => call('chat_session_remove', { id, revision }),
}
