import { defineStore } from 'pinia'
import { computed, ref, watch } from 'vue'
import { checkForUpdate, installUpdate } from '../api/commands'
import type { UpdateStatus } from '../api/types'
import { errorMessage } from '../utils/format'
import { useInstancesStore } from './instances'
import { usePluginsStore } from './plugins'
import { useSettingsStore } from './settings'
import { useTasksStore } from './tasks'

const SKIPPED_KEY = 'k0t1k.skippedUpdate'

/** Keep honoring the last version skipped in older launcher builds. */
function readSkipped(): string {
  try {
    return localStorage.getItem(SKIPPED_KEY) ?? ''
  } catch {
    return ''
  }
}

export const useUpdateStore = defineStore('update', () => {
  const instances = useInstancesStore()
  const plugins = usePluginsStore()
  const settings = useSettingsStore()
  const tasks = useTasksStore()
  const status = ref<UpdateStatus | null>(null)
  const checking = ref(false)
  const installing = ref(false)
  /** The last failed manual check or install; a failed startup check stays silent. */
  const error = ref('')
  const pendingVersion = ref<string | null>(null)

  const release = computed(() => (status.value?.status === 'available' ? status.value.release : null))
  const gameRunning = computed(() => instances.instances.some((i) => instances.stateOf(i.id) !== 'stopped'))
  const readyForAutomaticUpdate = computed(() => instances.loaded && !checking.value && !installing.value && !gameRunning.value
    && settings.settings?.updates.checkOnStartup && !status.value?.installBlocked
    && !tasks.tasks.some((task) => !task.finished && !task.error))

  /** `force` rechecks the remote release; `automatic` queues it after the startup check. */
  async function check(force: boolean, silent = false, automatic = false) {
    if (checking.value || installing.value) return
    checking.value = true
    if (!silent) error.value = ''
    try {
      status.value = await checkForUpdate(force)
      if (automatic && release.value && release.value.version !== readSkipped()) {
        pendingVersion.value = release.value.version
      }
    } catch (e) {
      // The backend has logged it; only an explicit check shows it.
      if (!silent) error.value = errorMessage(e)
    } finally {
      checking.value = false
    }
    // The plugin part of the check ran even when the launcher part failed.
    plugins.reload().catch((e: unknown) => console.warn('cannot reload the plugin list', e))
  }

  async function install(notify = false) {
    const version = release.value?.version
    if (!version || installing.value || gameRunning.value || status.value?.installBlocked) return
    pendingVersion.value = null
    installing.value = true
    error.value = ''
    try {
      await installUpdate(version)
    } catch (e) {
      error.value = errorMessage(e)
      if (notify) tasks.reportError(e)
    } finally {
      installing.value = false
    }
  }

  watch([pendingVersion, readyForAutomaticUpdate], ([version, ready]) => {
    if (!version || !ready) return
    pendingVersion.value = null
    if (release.value?.version === version) {
      // A failure is reported once, never an automatic retry loop.
      void install(true)
    }
  })

  return { status, checking, installing, error, release, gameRunning, check, install }
})
