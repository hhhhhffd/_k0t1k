import { defineStore } from 'pinia'
import { ref } from 'vue'
import * as api from '../api/commands'
import type { LoaderId, MissingDependency, ModCompat } from '../api/types'
import { checkMigratorFiles } from '../plugins/migrator'
import { installMigratorCandidate, type MigratorCandidate } from '../utils/migrationInstall'
import { migrationStrings } from '../utils/migrationStrings'
import { t } from '../i18n'
import { errorMessage, loaderOf, LOADER_LABELS, minecraftVersionOf } from '../utils/format'
import { baseName } from '../utils/useFileDrop'
import { useInstancesStore } from './instances'
import { useRatscanStore } from './ratscan'
import { useTasksStore } from './tasks'

export interface MigrationOption {
  id: string
  fileName: string
  path: string
  status: 'checking' | 'found' | 'not_found' | 'check_failed' | 'disabled' | 'installed' | 'partial'
  reason?: string
  candidate?: MigratorCandidate
}

/** Compatibility advice when adding, launching, or repairing installed mods. */
export interface ModCompatPrompt {
  instanceId: string
  /** In `add` mode, 'disable' means skip the incoming jars. `repair` never launches the game. */
  mode: 'launch' | 'add' | 'repair'
  paths: string[]
  minecraftVersion: string
  mods: ModCompat[]
  downloading: boolean
  migrationBusy: boolean
  migrationLoader?: LoaderId
  migrationLoaderVersion: string
  migration: MigrationOption[]
  handledPaths: Set<string>
  message: string | null
  error: string | null
  answer: (choice: Choice) => void
}

type Choice = 'launch' | 'disable' | 'cancel'

export const dependencyTask = (instanceId: string) => `mod-dependencies:${instanceId}`

export function dependencyName(id: string) {
  return id === 'fabric' || id === 'fabric_api' || id === 'fabric-api' ? 'Fabric API' : id
}

const loaderNames = (mod: ModCompat) => mod.madeForLoaders.map((id) => LOADER_LABELS[id]).join(' / ')

const dependencyText = (dependency: MissingDependency) =>
  dependency.installed
    ? t.modCompat.depWrongVersion(dependencyName(dependency.id), dependency.wanted ?? '?', dependency.installed)
    : dependency.wanted && dependency.wanted !== '*'
      ? t.modCompat.depMissingVersion(dependencyName(dependency.id), dependency.wanted)
      : t.modCompat.depMissing(dependencyName(dependency.id))

/** What the mod needs, in words: the loader or Minecraft version it is made for, then the mods it misses. */
export const needsOf = (mod: ModCompat) =>
  [mod.loaderMismatch ? t.modCompat.needsLoader(loaderNames(mod)) : mod.minecraftMismatch ? t.modCompat.needsVersion[mod.source ?? 'descriptor'](mod.needs ?? '?') : '', ...mod.dependencies.map(dependencyText)]
    .filter(Boolean)
    .join('; ')

export const useModCompatStore = defineStore('modCompat', () => {
  /** Mismatched mods of every instance seen so far, by file name. */
  const byFile = ref<Record<string, Record<string, ModCompat>>>({})
  const prompt = ref<ModCompatPrompt | null>(null)
  /** Resource lists reload after dependency downloads, including a partially failed install. */
  const changed = ref(0)
  const repairing = new Set<string>()
  let migrationCheck: { answer: ModCompatPrompt['answer']; controller: AbortController } | undefined

  function repairInProgress(instanceId: string) {
    if (!repairing.has(instanceId)) return false
    useTasksStore().toast(t.modCompat.repairInProgress)
    return true
  }

  async function refresh(instanceId: string) {
    const found = await api.modCompat(instanceId)
    byFile.value[instanceId] = Object.fromEntries(found.map((mod) => [mod.fileName, mod]))
    return found
  }

  /** The badge text: the loader or version problem first, else the missing mod (or how many). */
  const label = (mod: ModCompat) => {
    if (mod.loaderMismatch) return t.modCompat.madeForLoader(loaderNames(mod))
    if (mod.minecraftMismatch) return t.modCompat.madeFor[mod.source ?? 'descriptor'](mod.needs ?? '?')
    return mod.dependencies.length === 1 ? dependencyText(mod.dependencies[0]) : t.modCompat.depsLabel(mod.dependencies.length)
  }
  /** The badge tooltip: every problem, and who says so. */
  const hint = (mod: ModCompat) => {
    if (mod.loaderMismatch) return t.modCompat.loaderHint(loaderNames(mod))
    const parts = mod.dependencies.length ? [t.modCompat.depsHint(mod.dependencies.map(dependencyText).join('; '))] : []
    if (mod.minecraftMismatch) parts.unshift(t.modCompat.versionHint[mod.source ?? 'descriptor'](mod.needs ?? '?'))
    return parts.join(' ')
  }

  async function ask(instanceId: string, mode: ModCompatPrompt['mode'], mods: ModCompat[], paths: string[] = [], handledPaths = new Set<string>()): Promise<Choice> {
    const instance = useInstancesStore().instances.find((i) => i.id === instanceId)
    // A second question while one is open cancels the first one instead of leaving it pending forever.
    prompt.value?.answer('cancel')
    let current: ModCompatPrompt | undefined
    const choice = await new Promise<Choice>((resolve) => {
      const loader = instance && loaderOf(instance)
      const migrationLoader = loader && !loader.disabled ? loader.id : undefined
      const migration: MigrationOption[] = mode === 'add' && migrationLoader
        ? mods.filter((mod) => mod.minecraftMismatch || mod.loaderMismatch).flatMap((mod, index) => {
          const matches = paths.filter((path) => baseName(path) === mod.fileName)
          return matches.length === 1 ? [{ id: String(index), fileName: mod.fileName, path: matches[0]!, status: 'checking' as const }] : []
        }) : []
      const answer = (choice: Choice) => {
        if (migrationCheck?.answer === answer) migrationCheck.controller.abort()
        resolve(choice)
      }
      current = { instanceId, mode, paths, minecraftVersion: instance ? minecraftVersionOf(instance) : '?', mods, downloading: false, migrationBusy: false, migrationLoader, migrationLoaderVersion: loader?.version ?? '', migration, handledPaths, message: null, error: null, answer }
      prompt.value = current
      if (migration.length) void checkMigration()
    })
    // Close the dialog only if it still shows this question; compared by `answer` because the ref holds a proxy.
    if (prompt.value && prompt.value.answer === current?.answer) prompt.value = null
    return choice
  }

  async function checkMigration() {
    const current = prompt.value
    if (!current?.migrationLoader || current.migrationBusy || migrationCheck?.answer === current.answer) return
    const pending = current.migration.filter((option) => option.status !== 'installed' && option.status !== 'partial')
    if (!pending.length) return
    const controller = new AbortController()
    const check = { answer: current.answer, controller }
    migrationCheck = check
    for (const option of pending) { option.status = 'checking'; option.reason = undefined }
    try {
      const results = await checkMigratorFiles(current.instanceId, pending.map(({ id, fileName, path }) => ({ id, fileName, path })), {
        minecraftVersion: current.minecraftVersion,
        loader: current.migrationLoader === 'neoForge' ? 'neoforge' : current.migrationLoader,
      }, controller.signal)
      if (controller.signal.aborted || prompt.value?.answer !== current.answer) return
      for (const option of pending) {
        const result = results.find((item) => item.id === option.id)
        if (!result) { option.status = 'check_failed'; continue }
        option.status = result.status
        if (result.status === 'found') option.candidate = result.candidate
        else if (result.status === 'not_found' || result.status === 'check_failed') option.reason = result.reason
      }
    } catch (error) {
      if (!controller.signal.aborted && prompt.value?.answer === current.answer) {
        for (const option of pending) { option.status = 'check_failed'; option.reason = errorMessage(error) }
      }
    } finally {
      if (migrationCheck === check) migrationCheck = undefined
    }
  }

  async function installMigration(option: MigrationOption) {
    const current = prompt.value
    if (!current || current.migrationBusy || current.downloading || !current.migrationLoader || option.status !== 'found' || !option.candidate) return
    const instance = useInstancesStore().instances.find((item) => item.id === current.instanceId)
    const loader = instance && loaderOf(instance)
    if (!instance || minecraftVersionOf(instance) !== current.minecraftVersion || !loader || loader.disabled || loader.id !== current.migrationLoader) {
      option.status = 'check_failed'
      option.reason = migrationStrings().targetChanged
      return
    }
    current.migrationBusy = true
    current.error = null
    current.message = null
    try {
      const report = await installMigratorCandidate(current.instanceId, option.candidate, { minecraftVersion: current.minecraftVersion, loader: current.migrationLoader })
      useTasksStore().showBlocked(report.blocked, current.instanceId)
      const platform = option.candidate.platform === 'curseforge' ? 'curseForge' : 'modrinth'
      const installed = report.installed.some((item) => !item.isDependency && item.platform === platform && item.projectId === option.candidate!.projectId)
      const incomplete = !!(report.blocked.length || report.unresolvedDependencies.length)
      if (report.installed.length) useRatscanStore().scanAdded(current.instanceId, report.installed.map((item) => item.fileName))
      if (installed) {
        current.handledPaths.add(option.path)
        option.status = incomplete ? 'partial' : 'installed'
        const index = current.mods.findIndex((mod) => mod.fileName === option.fileName)
        if (index !== -1) current.mods.splice(index, 1)
      }
      current.message = (incomplete ? (installed ? migrationStrings().partial : migrationStrings().noInstall)
        : installed ? migrationStrings().installed : migrationStrings().noInstall)
        + (report.unresolvedDependencies.length ? ` ${report.unresolvedDependencies.join(', ')}` : '')
      changed.value++
    } catch (error) {
      current.error = errorMessage(error)
    } finally {
      current.migrationBusy = false
    }
  }

  /** Opens the same repair flow from a mod badge or a notification; it never starts the game. */
  async function openDependencies(instanceId: string) {
    if (repairInProgress(instanceId)) return
    const affected = (mods: ModCompat[]) => mods.filter((mod) => mod.enabled && mod.dependencies.length)
    // A badge was already backed by a scan. Open it immediately; the installer rechecks the files.
    const cached = affected(Object.values(byFile.value[instanceId] ?? {}))
    if (cached.length) {
      await ask(instanceId, 'repair', cached)
      return
    }
    const mods = await useTasksStore().guard(() => refresh(instanceId))
    if (!mods || repairInProgress(instanceId)) return
    const missing = affected(mods)
    if (missing.length) await ask(instanceId, 'repair', missing)
    else useTasksStore().toast(t.modCompat.dependenciesReady, 'ok')
  }

  async function downloadDependencies() {
    const current = prompt.value
    if (!current || current.downloading || current.migrationBusy || repairInProgress(current.instanceId)) return
    const tasks = useTasksStore()
    const isVisible = () => prompt.value?.answer === current.answer
    repairing.add(current.instanceId)
    current.downloading = true
    current.message = null
    current.error = null
    try {
      const paths = current.paths.filter((path) => !current.handledPaths.has(path))
      const report = await api.installMissingModDependencies(current.instanceId, paths)
      tasks.showBlocked(report.blocked, current.instanceId)
      const added = report.installed.map((mod) => mod.fileName)
      if (added.length) useRatscanStore().scanAdded(current.instanceId, added)
      const mods = current.mode === 'add'
        ? await api.modCompatFiles(current.instanceId, paths)
        : (await refresh(current.instanceId)).filter((mod) => mod.enabled)
      const missing = [...new Set(report.unresolvedDependencies.map(dependencyName))]
      const ready = !missing.length && !report.blocked.length && !mods.some((mod) => mod.dependencies.length)
      const message = missing.length
        ? t.modCompat.dependenciesUnresolved(missing.join(', '))
        : ready
          ? t.modCompat.dependenciesReady
          : t.modCompat.dependenciesStillMissing
      if (!isVisible()) {
        const action = !ready && current.mode !== 'add'
          ? { label: t.modCompat.reviewDependencies, run: () => void openDependencies(current.instanceId) }
          : undefined
        tasks.toast(added.length ? `${t.modCompat.dependenciesInstalled(added.length)} ${message}` : message, ready ? 'ok' : 'info', action)
        return
      }
      // Keep the caller's array in sync: "skip" / "disable" must act on the remaining problems only.
      current.mods.splice(0, current.mods.length, ...(current.mode === 'repair' ? mods.filter((mod) => mod.dependencies.length) : mods))
      current.message = added.length ? `${t.modCompat.dependenciesInstalled(added.length)} ${message}` : message
      // Adding continues automatically, but only as long as the original dialog is still open.
      if (current.mode === 'add' && !current.mods.length && ready) {
        if (added.length) tasks.toast(t.modCompat.dependenciesInstalled(added.length), 'ok')
        current.answer('launch')
      }
    } catch (error) {
      const detail = errorMessage(error)
      if (isVisible()) current.error = detail
      else tasks.reportError(error, t.modCompat.downloadFailed)
    } finally {
      repairing.delete(current.instanceId)
      current.downloading = false
      changed.value++
    }
  }

  function closePrompt() {
    const current = prompt.value
    if (!current || current.migrationBusy) return
    prompt.value = null
    current.answer('cancel')
    if (current.downloading) {
      const notice = current.mode === 'launch' ? t.modCompat.backgroundLaunch : current.mode === 'add' ? t.modCompat.backgroundAdd : t.modCompat.backgroundRepair
      useTasksStore().toast(notice)
    }
  }

  /**
   * Checks jars before they are added. Resolves to the paths to add (mismatched ones dropped on "skip"),
   * or null when the user cancels. A failed check adds everything: it is advice.
   */
  async function confirmAdd(instanceId: string, paths: string[]): Promise<string[] | null> {
    if (repairInProgress(instanceId)) return null
    let mods: ModCompat[]
    try {
      mods = await api.modCompatFiles(instanceId, paths)
    } catch (e) {
      console.warn('cannot check the new mods against the instance', e)
      return paths
    }
    if (!mods.length) return paths
    const handled = new Set<string>()
    const choice = await ask(instanceId, 'add', mods, paths, handled)
    if (choice === 'cancel') return null
    const remaining = paths.filter((path) => !handled.has(path))
    if (choice === 'launch') return remaining
    const skipped = new Set(mods.map((mod) => mod.fileName))
    return remaining.filter((path) => !skipped.has(baseName(path)))
  }

  /** Asks what to do when enabled mods declare another version or loader. Resolves to false when the launch is cancelled. */
  async function confirmLaunch(instanceId: string): Promise<boolean> {
    if (repairInProgress(instanceId)) return false
    let mods: ModCompat[]
    try {
      mods = (await api.modCompat(instanceId)).filter((mod) => mod.enabled)
    } catch (e) {
      // The check is advice: failing to read the jars must not stop the game.
      console.warn('cannot check the mods against the instance', e)
      return true
    }
    if (!mods.length) return true
    const choice = await ask(instanceId, 'launch', mods)
    if (choice === 'cancel') return false
    if (choice === 'disable') {
      for (const mod of mods) await api.toggleResource(instanceId, 'mod', mod.fileName, false)
      await refresh(instanceId).catch((e: unknown) => console.warn('cannot refresh the mod check', e))
    }
    return true
  }

  return { byFile, prompt, changed, refresh, label, hint, confirmLaunch, confirmAdd, openDependencies, downloadDependencies, closePrompt, checkMigration, installMigration }
})
