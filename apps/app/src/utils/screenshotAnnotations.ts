import { ref } from 'vue'
import * as api from '../api/commands'
import type { MediaItem, ScreenshotEditDocument } from '../api/types'
import { errorMessage } from './format'

type Item = Pick<MediaItem, 'source' | 'instanceId' | 'fileName' | 'path'>
type Entry = {
  pending: ScreenshotEditDocument | null
  running: Promise<void> | null
  error: ReturnType<typeof ref<string>>
  editedAt: ReturnType<typeof ref<number | null>>
  saving: ReturnType<typeof ref<boolean>>
}

// Keep pending work alive when the editor unmounts and serialize writes for the same file.
const entries = new Map<string, Entry>()
export function annotationsFor(item: Item, reportError: (message: string) => void) {
  let entry = entries.get(item.path)
  if (!entry) {
    entry = { pending: null, running: null, error: ref(''), editedAt: ref(null), saving: ref(false) }
    entries.set(item.path, entry)
  }
  const state = entry
  function flush() {
    if (state.running || !state.pending) return
    state.error.value = ''
    state.saving.value = true
    state.running = (async () => {
      while (state.pending) {
        const edit = state.pending
        try {
          const editedAt = await api.saveScreenshotAnnotations(item, edit)
          state.editedAt.value = editedAt
          if (state.pending === edit) state.pending = null
        } catch (error) {
          state.error.value = errorMessage(error)
          reportError(state.error.value)
          break
        }
      }
    })().finally(() => { state.running = null; state.saving.value = false })
  }
  return {
    error: state.error,
    editedAt: state.editedAt,
    saving: state.saving,
    save(edit: ScreenshotEditDocument) { state.pending = edit; flush() },
    retry: flush,
    async load() {
      if (state.running) await state.running
      if (state.pending) return { edit: state.pending, editedAt: state.editedAt.value }
      const saved = await api.loadScreenshotAnnotations(item)
      state.editedAt.value = saved?.editedAt ?? null
      return saved
    },
  }
}
