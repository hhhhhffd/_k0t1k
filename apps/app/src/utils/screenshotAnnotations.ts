import { ref } from 'vue'
import * as api from '../api/commands'
import type { MediaItem, ScreenshotEditDocument } from '../api/types'
import { errorMessage } from './format'

type Item = Pick<MediaItem, 'source' | 'instanceId' | 'fileName' | 'path'>
type Pending = { edit: ScreenshotEditDocument; revision: string }
type Entry = {
  pending: Pending | null
  running: Promise<void> | null
  error: ReturnType<typeof ref<string>>
  editedAt: ReturnType<typeof ref<number | null>>
  saving: ReturnType<typeof ref<boolean>>
}

const prefix = 'screenshot-annotations-v1:'
const entries = new Map<string, Entry>()
export function annotationsFor(item: Item, reportError: (message: string) => void) {
  // Absolute paths distinguish portable profiles as well as files within a profile.
  const identity = JSON.stringify([item.source, item.instanceId, item.path])
  let entry = entries.get(identity)
  if (!entry) {
    entry = { pending: null, running: null, error: ref(''), editedAt: ref(null), saving: ref(false) }
    entries.set(identity, entry)
  }
  const state = entry
  let revision: string | null = null
  const key = (revision: string) => prefix + JSON.stringify([identity, revision])
  function fail(error: unknown) {
    state.error.value = errorMessage(error)
    reportError(state.error.value)
  }
  function journal(pending: Pending) {
    try {
      const storage = localStorage, k = key(pending.revision)
      const value = JSON.stringify(pending.edit)
      if (value.length > 1_000_000) throw new Error('Annotation recovery journal exceeds its size limit')
      if (storage.getItem(k) === null && Object.keys(storage).filter(name => name.startsWith(prefix)).length >= 20) {
        throw new Error('Annotation recovery journal is full')
      }
      storage.setItem(k, value)
    } catch (error) { fail(error) }
  }
  function flush() {
    if (state.running || !state.pending) return
    state.saving.value = true
    let failed: Pending | null = null
    state.running = (async () => {
      while (state.pending) {
        const pending = state.pending
        try {
          const editedAt = await api.saveScreenshotAnnotations(item, pending.edit, pending.revision)
          state.editedAt.value = editedAt
          if (state.pending === pending) {
            state.pending = null
            state.error.value = ''
          }
          if (state.pending?.revision !== pending.revision) {
            try { localStorage.removeItem(key(pending.revision)) } catch (error) { fail(error) }
          }
        } catch (error) {
          failed = pending
          fail(error)
          break
        }
      }
    })().finally(() => {
      state.running = null
      state.saving.value = false
      // A new edit can arrive after the loop exits but before this callback runs.
      if (state.pending && state.pending !== failed) flush()
    })
  }
  return {
    error: state.error,
    editedAt: state.editedAt,
    saving: state.saving,
    save(edit: ScreenshotEditDocument) {
      if (!revision) return
      const pending = { edit, revision }
      state.pending = pending
      journal(pending)
      flush()
    },
    retry: flush,
    async load() {
      if (state.running) await state.running
      const result = await api.loadScreenshotAnnotations(item)
      revision = result.sourceRevision
      state.editedAt.value = result.saved?.editedAt ?? null
      if (state.pending?.revision !== result.sourceRevision) state.pending = null
      if (!state.pending) {
        try {
          const raw = localStorage.getItem(key(result.sourceRevision))
          if (raw) state.pending = { edit: JSON.parse(raw) as ScreenshotEditDocument, revision: result.sourceRevision }
        } catch (error) { fail(error) }
      }
      if (state.pending) {
        const edit = state.pending.edit
        flush()
        return { edit, editedAt: state.editedAt.value }
      }
      return result.saved
    },
  }
}
