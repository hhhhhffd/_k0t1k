import type { Instance, LoaderId, LocalResource } from '../api/types'
import type { MigratorResult } from '../plugins/migrator'

export interface MigrationDraft {
  minecraftVersion: string
  loader: LoaderId
  loaderVersion: string
  phase: 'review' | 'done'
  mods: LocalResource[]
  results: MigratorResult[]
  chosen: string[]
  skipped: string[]
  copy: Instance | null
  installErrors: string[]
  missingDeps: string[]
  blocked: number
}

// Only kept for this launcher session, so leaving for the workshop does not discard the review.
const drafts = new Map<string, MigrationDraft>()
export const getMigrationDraft = (instanceId: string) => drafts.get(instanceId)
export const saveMigrationDraft = (instanceId: string, draft: MigrationDraft) => drafts.set(instanceId, draft)
export const clearMigrationDraft = (instanceId: string) => drafts.delete(instanceId)
