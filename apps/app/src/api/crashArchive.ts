import { call } from './commands'
import type { AiCrashPreview, SessionId } from './types'

export interface CrashArchiveEntry {
  id: string
  instanceId: string
  instanceName: string
  sessionId: SessionId | null
  source?: 'live' | 'imported'
  hasProvenLog?: boolean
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

export interface ImportCrashResult { imported: number; skipped: number; errors: string[] }
export const importExistingCrashes = () => call<ImportCrashResult>('import_existing_crashes')
export const listCrashArchive = () => call<CrashArchiveEntry[]>('list_crash_archive')
export const getCrashArchive = (id: string) => call<ArchivedCrash>('get_crash_archive', { id })
export const prepareArchivedCrash = (id: string) => call<AiCrashPreview>('prepare_archived_crash', { id })
export const analyzeArchivedCrash = (id: string, preview: AiCrashPreview, language: 'ru' | 'en') =>
  call<string>('analyze_archived_crash', { id, preview, language })
