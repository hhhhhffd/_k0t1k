import { call } from './commands'
import type { AiCrashPreview, SessionId } from './types'

export interface CrashArchiveEntry {
  id: string
  instanceId: string
  instanceName: string
  sessionId: SessionId
  startedAt: string
  exitCode: number | null
  hasCrashReport: boolean
  logTruncated: boolean
  reportTruncated: boolean
}

export interface ArchivedCrash extends CrashArchiveEntry {
  log: string
  crashReport: string | null
}

export const listCrashArchive = () => call<CrashArchiveEntry[]>('list_crash_archive')
export const getCrashArchive = (id: string) => call<ArchivedCrash>('get_crash_archive', { id })
export const prepareArchivedCrash = (id: string) => call<AiCrashPreview>('prepare_archived_crash', { id })
export const analyzeArchivedCrash = (id: string, preview: AiCrashPreview, language: 'ru' | 'en') =>
  call<string>('analyze_archived_crash', { id, preview, language })
