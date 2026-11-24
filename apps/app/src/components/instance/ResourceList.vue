<script lang="ts">
import type { AvailableUpdate } from '../../api/types'

/** Automatic update checks per `instance:kind`, so switching tabs does not query the catalogs again. */
const updateCache = new Map<string, { at: number; updates: AvailableUpdate[] }>()
const UPDATE_CHECK_TTL_MS = 10 * 60 * 1000
</script>

<script setup lang="ts">
import {
  Archive,
  ArrowDown,
  ArrowUp,
  ArrowUpCircle,
  ArrowUpFromLine,
  Ban,
  CircleCheck,
  Download,
  ExternalLink,
  FilePlus,
  FolderCog,
  FolderOpen,
  History,
  ListOrdered,
  Lock,
  LockOpen,
  PackageCheck,
  RefreshCw,
  Repeat,
  Search,
  ShieldCheck,
  Trash2,
  TriangleAlert,
  Wrench,
} from '@lucide/vue'
import { open } from '@tauri-apps/plugin-dialog'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import * as api from '../../api/commands'
import { isTauri } from '../../api/commands'
import type { BlockedFile, JarScan, LocalResource, LocalResourceKind } from '../../api/types'
import { t } from '../../i18n'
import { useInstancesStore } from '../../stores/instances'
import { usePacksStore, type PackResult } from '../../stores/packs'
import { needsOf, useModCompatStore } from '../../stores/modCompat'
import { badgeOf, useRatscanStore } from '../../stores/ratscan'
import { useTasksStore } from '../../stores/tasks'
import { openExternal } from '../../utils/external'
import { errorMessage, formatBytes, loaderOf, minecraftVersionOf, formatRelative, originProject, plainText, PLATFORM_LABELS } from '../../utils/format'
import { addFilesToInstance } from '../../utils/addFiles'
import { useMarquee } from '../../utils/useMarquee'
import { useViewMode } from '../../utils/useViewMode'
import ActionPanel from '../ActionPanel.vue'
import type { PanelAction } from '../ActionPanel.vue'
import ChangeVersionDialog from '../ChangeVersionDialog.vue'
import CompressPackDialog from './CompressPackDialog.vue'
import ConfirmDialog from '../ConfirmDialog.vue'
import ContentDialog from '../ContentDialog.vue'
import ContextMenu from '../ContextMenu.vue'
import EmptyState from '../EmptyState.vue'
import MarqueeBox from '../MarqueeBox.vue'
import ModalDialog from '../ModalDialog.vue'
import ModListDialog from '../ModListDialog.vue'
import ScanDetailsDialog from '../ScanDetailsDialog.vue'
import ToggleSwitch from '../ToggleSwitch.vue'
import ViewToggle from '../ViewToggle.vue'

const props = defineProps<{ instanceId: string; kind: LocalResourceKind; sharedNote?: string }>()
const showContent = ref(false)
const showList = ref(false)
const changingVersion = ref<LocalResource | null>(null)
const tasks = useTasksStore()
const ratscan = useRatscanStore()
const packs = usePacksStore()
const modCompat = useModCompatStore()

const resources = ref<LocalResource[]>([])
const loading = ref(true)
const filter = ref('')
const updates = ref<Map<string, AvailableUpdate>>(new Map())
const checking = ref(false)
const toDelete = ref<LocalResource[] | null>(null)
/** Progress of "update all"; `null` when it is not running. */
const bulk = ref<{ done: number; total: number } | null>(null)

const displayName = (r: LocalResource) => plainText(r.metadata?.name ?? '') || plainText(r.fileName)
const projectOf = (r: LocalResource) => (r.origin ? originProject(r.origin) : undefined)

type SortKey = 'name' | 'modified'
const sortKey = ref<SortKey>('name')
const sortAsc = ref(true)
function sortBy(key: SortKey) {
  if (sortKey.value === key) sortAsc.value = !sortAsc.value
  else {
    sortKey.value = key
    sortAsc.value = key !== 'modified'
  }
}
const sortValue: Record<SortKey, (r: LocalResource) => string> = {
  name: displayName,
  modified: (r) => r.modified ?? '',
}

const visible = computed(() => {
  const needle = filter.value.trim().toLowerCase()
  const value = sortValue[sortKey.value]
  return resources.value
    .filter((r) => !needle || r.fileName.toLowerCase().includes(needle) || displayName(r).toLowerCase().includes(needle))
    .sort((a, b) => value(a).localeCompare(value(b), undefined, { numeric: true, sensitivity: 'base' }) * (sortAsc.value ? 1 : -1))
})

const selected = ref(new Set<string>())
let anchor: string | null = null
const listRoot = ref<HTMLElement | null>(null)
const { box } = useMarquee(selected, listRoot, onKey)
const selectedItems = computed(() => resources.value.filter((r) => selected.value.has(r.fileName)))
const single = computed(() => (selectedItems.value.length === 1 ? selectedItems.value[0]! : null))

function select(r: LocalResource, e: MouseEvent) {
  const next = new Set(e.ctrlKey || e.metaKey || e.shiftKey ? selected.value : [])
  if (e.shiftKey && anchor) {
    const names = visible.value.map((x) => x.fileName)
    const [from, to] = [names.indexOf(anchor), names.indexOf(r.fileName)].sort((a, b) => a - b)
    if (from! >= 0) names.slice(from, to! + 1).forEach((name) => next.add(name))
  } else if ((e.ctrlKey || e.metaKey) && next.has(r.fileName)) {
    next.delete(r.fileName)
  } else {
    next.add(r.fileName)
  }
  if (!e.shiftKey) anchor = r.fileName
  selected.value = next
}
function onKey(e: KeyboardEvent) {
  if (e.code === 'KeyA' && (e.ctrlKey || e.metaKey)) {
    e.preventDefault()
    selected.value = new Set(visible.value.map((r) => r.fileName))
  } else if (e.key === 'Delete' && selectedItems.value.length) {
    toDelete.value = selectedItems.value
  } else if (e.key === 'Escape') {
    selected.value = new Set()
  }
}

/** Reloads the list in place: `loading` stays false, so the list is not replaced by a placeholder and keeps its scroll position. */
async function load() {
  resources.value = (await tasks.guard(() => api.listLocalResources(props.instanceId, props.kind))) ?? []
  // Keep the selection of files that still exist (a toggle renames `x` to `x.disabled`, so match the base name too).
  const base = (name: string) => name.replace(/\.disabled$/, '')
  const kept = new Set([...selected.value].map(base))
  selected.value = new Set(resources.value.filter((r) => kept.has(base(r.fileName))).map((r) => r.fileName))
  const present = new Set(resources.value.map((r) => r.fileName))
  updates.value = new Map([...updates.value].filter(([name]) => present.has(name)))
  loading.value = false
  // Badges are an extra: a failure to read them must not hide the list.
  const extras = props.kind === 'mod' ? Promise.all([ratscan.refresh(props.instanceId), modCompat.refresh(props.instanceId)]) : props.kind === 'resourcePack' ? packs.refresh(props.instanceId) : undefined
  extrasDone = extras?.catch((e: unknown) => console.warn('cannot read the plugin results', e))
}
let extrasDone: Promise<unknown> | undefined
async function openTab() {
  updates.value = new Map()
  loading.value = true
  await load()
  const cached = updateCache.get(cacheKey())
  if (cached && Date.now() - cached.at < UPDATE_CHECK_TTL_MS) updates.value = new Map(cached.updates.map((u) => [u.fileName, u]))
  else if (resources.value.length) await checkUpdates(true)
}
onMounted(openTab)
watch(() => [props.instanceId, props.kind], openTab)
watch(() => packs.changed, load)
watch(() => modCompat.changed, () => { if (props.kind === 'mod') void load() })

// There is no file watcher: files copied in with the file manager show up when the launcher window gets focus again.
let syncing = false
async function syncWithDisk() {
  if (syncing || loading.value || document.visibilityState === 'hidden') return
  syncing = true
  try {
    const before = new Set(resources.value.map((r) => r.fileName))
    await load()
    await extrasDone
    if (props.kind !== 'mod') return
    const instance = instances.instances.find((i) => i.id === props.instanceId)
    const have = instance ? (loaderOf(instance)?.label ?? minecraftVersionOf(instance)) : '?'
    for (const mod of Object.values(modCompat.byFile[props.instanceId] ?? {})) {
      if (before.has(mod.fileName) || !mod.enabled) continue
      // only a loader or Minecraft version problem is compared with what the instance has
      const here = mod.loaderMismatch || !instance ? have : minecraftVersionOf(instance)
      const message = mod.loaderMismatch || mod.minecraftMismatch ? t.modCompat.addedMismatch(mod.fileName, needsOf(mod), here) : t.modCompat.addedProblem(mod.fileName, needsOf(mod))
      const instanceId = props.instanceId
      tasks.toast(message, 'error', mod.dependencies.length ? { label: t.modCompat.downloadDependencies, run: () => void modCompat.openDependencies(instanceId) } : undefined)
    }
  } finally {
    syncing = false
  }
}
onMounted(() => {
  window.addEventListener('focus', syncWithDisk)
  document.addEventListener('visibilitychange', syncWithDisk)
})
onBeforeUnmount(() => {
  window.removeEventListener('focus', syncWithDisk)
  document.removeEventListener('visibilitychange', syncWithDisk)
})

// ---- RatScan (mods) ----
const instances = useInstancesStore()
const view = useViewMode('resources')
/** The mod check result for the status line; `null` until the check has finished. */
const compatSummary = computed(() => {
  if (props.kind !== 'mod') return null
  const found = modCompat.byFile[props.instanceId]
  const instance = instances.instances.find((i) => i.id === props.instanceId)
  if (!found || !instance) return null
  const mismatched = Object.keys(found).length
  return mismatched ? { ok: false, text: t.modCompat.someMismatch(mismatched) } : { ok: true, text: t.modCompat.allFit(minecraftVersionOf(instance)) }
})
const jarsByName = computed(() => new Map((ratscan.jars[props.instanceId] ?? []).map((jar) => [jar.fileName, jar])))
const scanning = computed(() => ratscan.progress?.instanceId === props.instanceId)
const scanDetails = ref<JarScan | null>(null)
async function scanMods() {
  const scanned = await tasks.guard(() => ratscan.scan(props.instanceId))
  if (scanned !== undefined) tasks.toast(scanned ? t.scan.done(scanned) : t.scan.nothingNew, 'ok')
}
const badgeClass = { clean: 'badge-ok', suspicious: 'badge-warn', dangerous: 'badge-danger', unknown: '' } as const
const badgeText = computed(() => ({ clean: t.scan.clean, suspicious: t.scan.suspicious, dangerous: t.scan.dangerous, unknown: t.scan.unknown }))

// ---- packconv (resource packs) ----
const packBusy = ref(false)
const packProgress = ref<{ done: number; total: number; fileName: string } | null>(null)
const packResult = ref<(PackResult & { title: string }) | null>(null)
const batchPackResult = ref<{ target: string; results: { fileName: string; result?: PackResult; error?: string }[] } | null>(null)
const isZipPack = (r: LocalResource) => props.kind === 'resourcePack' && (r.isDir || /\.zip(\.disabled)?$/i.test(r.fileName))
const mismatchOf = (r: LocalResource) => packs.compat[props.instanceId]?.[r.fileName]
async function runPackTool(action: () => Promise<PackResult & { title: string }>) {
  packBusy.value = true
  try {
    const result = await tasks.guard(action)
    if (result) packResult.value = result
    await load()
  } finally {
    packBusy.value = false
  }
}
async function convertPacks(items: LocalResource[], instanceId: string, target: string) {
  if (packBusy.value || !items.length) return
  packBusy.value = true
  const results: { fileName: string; result?: PackResult; error?: string }[] = []
  packProgress.value = { done: 0, total: items.length, fileName: items[0]!.fileName }
  try {
    for (const item of items) {
      packProgress.value.fileName = item.fileName
      try {
        results.push({ fileName: item.fileName, result: await packs.convert(instanceId, item.fileName, target) })
      } catch (e) {
        results.push({ fileName: item.fileName, error: errorMessage(e) })
      }
      packProgress.value.done++
    }
    batchPackResult.value = { target, results }
  } finally {
    try {
      if (props.instanceId === instanceId && props.kind === 'resourcePack') await load()
    } finally {
      packProgress.value = null
      packBusy.value = false
    }
  }
}
const repairPack = (r: LocalResource) => runPackTool(async () => ({ ...(await packs.repair(props.instanceId, r.fileName)), title: t.packs.repair }))
async function fixNested(items: LocalResource[]) {
  let fixed = 0
  await forEach(items, async (r) => {
    if (await api.fixNestedPack(props.instanceId, props.kind, r.fileName)) fixed++
  })
  if (fixed) tasks.toast(t.packs.fixedCount(fixed), 'ok')
}
const compressing = ref<LocalResource | null>(null)
async function packCompressed(zipName: string) {
  compressing.value = null
  tasks.toast(t.compress.done(zipName), 'ok')
  await load()
}
const targetVersion = ref<string | null>(null)
watch(
  () => [props.instanceId, props.kind],
  async ([instanceId, kind], _previous, onCleanup) => {
    let current = true
    onCleanup(() => { current = false })
    targetVersion.value = null
    const target = kind === 'resourcePack' ? await packs.targetFor(instanceId as string).catch(() => null) : null
    if (current) targetVersion.value = target
  },
  { immediate: true },
)

/** The first failure stops the rest. */
async function forEach(items: LocalResource[], action: (r: LocalResource) => Promise<void>) {
  await tasks.guard(async () => {
    for (const r of items) await action(r)
  })
  await load()
}
const setEnabled = (items: LocalResource[], enabled: boolean) =>
  forEach(
    items.filter((r) => r.enabled !== enabled),
    async (r) => {
      await api.toggleResource(props.instanceId, props.kind, r.fileName, enabled)
      r.enabled = enabled
    },
  )

async function confirmDelete() {
  const items = toDelete.value
  toDelete.value = null
  if (items) await forEach(items, (r) => api.deleteResource(props.instanceId, props.kind, r.fileName))
}

const cacheKey = () => `${props.instanceId}:${props.kind}`
const forgetCheck = () => updateCache.delete(cacheKey())

/** `silent`: the automatic check, which reports nothing when all is up to date. */
async function checkUpdates(silent = false) {
  if (checking.value) return
  checking.value = true
  const found = await (silent
    ? api.checkUpdates(props.instanceId, props.kind).catch((e: unknown) => {
        console.warn('automatic update check failed', e)
        return undefined
      })
    : tasks.guard(() => api.checkUpdates(props.instanceId, props.kind)))
  checking.value = false
  if (!found) return
  updateCache.set(cacheKey(), { at: Date.now(), updates: found })
  updates.value = new Map(found.map((u) => [u.fileName, u]))
  // files identified by the check now have catalog metadata
  await load()
  if (!silent && !found.length) tasks.toast(t.instance.noUpdates, 'ok')
}

async function applyUpdate(r: LocalResource) {
  const update = updates.value.get(r.fileName)
  if (!update) return
  const report = await tasks.guard(() => api.installVersion(props.instanceId, update.latest, props.kind))
  if (!report) return
  tasks.showBlocked(report.blocked, props.instanceId)
  // core replaces the old file of an already installed project, so nothing is deleted here
  tasks.toast(t.instance.updated, 'ok')
  forgetCheck()
  updates.value = new Map([...updates.value].filter(([name]) => name !== r.fileName))
  noteAdded(report.installed.map((i) => i.fileName))
  await load()
}

async function updateAll() {
  const pending = [...updates.value.values()]
  bulk.value = { done: 0, total: pending.length }
  const blocked: BlockedFile[] = []
  let updated = 0
  for (const update of pending) {
    try {
      const report = await api.installVersion(props.instanceId, update.latest, props.kind)
      blocked.push(...report.blocked)
      noteAdded(report.installed.map((i) => i.fileName))
      updated++
    } catch (e) {
      tasks.toast(t.updates.updateFailed(update.name, errorMessage(e)), 'error')
    }
    bulk.value.done++
  }
  bulk.value = null
  forgetCheck()
  updates.value = new Map()
  tasks.showBlocked(blocked, props.instanceId)
  if (updated) tasks.toast(t.updates.updatedAll(updated), 'ok')
  await load()
}

/** New files: scan jars in the background, offer to convert packs made for another version. */
function noteAdded(fileNames: string[]) {
  forgetCheck()
  if (props.kind === 'mod') ratscan.scanAdded(props.instanceId, fileNames)
  else if (props.kind === 'resourcePack') void packs.offerConversion(props.instanceId, fileNames)
}

const fileExtensions: Record<LocalResourceKind, string[]> = {
  mod: ['jar', 'litemod', 'zip'],
  resourcePack: ['zip'],
  shaderPack: ['zip'],
  dataPack: ['zip'],
}
async function addFiles() {
  const picked = isTauri
    ? await open({ multiple: true, filters: [{ name: t.instance.fileFilter, extensions: fileExtensions[props.kind] }] })
    : ['C:\\Downloads\\sodium-fabric-0.6.0.jar']
  const paths = Array.isArray(picked) ? picked : picked ? [picked] : []
  if (!paths.length) return
  if (!(await addFilesToInstance(props.instanceId, props.kind, paths))) return
  forgetCheck()
  await load()
}

function openHomepages(items: LocalResource[]) {
  for (const url of items.map((r) => projectOf(r)?.url).filter((url) => url !== undefined)) void tasks.guard(() => openExternal(url))
}
async function versionChanged(fileNames: string[]) {
  noteAdded(fileNames)
  await load()
}

const isLocked = (r: LocalResource) => r.origin?.['x-prismlauncher-lock-update'] === true
async function setLocked(items: LocalResource[], locked: boolean) {
  await tasks.guard(async () => {
    for (const r of items) {
      await api.setUpdateLock(props.instanceId, props.kind, r.fileName, locked)
      if (r.origin) r.origin['x-prismlauncher-lock-update'] = locked
    }
  })
  if (locked) updates.value = new Map([...updates.value].filter(([name]) => !items.some((r) => r.fileName === name)))
}

function closeContent() {
  showContent.value = false
  void load()
}

/** Shared by the side panel and the right-click menu. */
const selectionActions = computed<PanelAction[]>(() => {
  const items = selectedItems.value
  const one = single.value
  const fromCatalog = items.filter((r) => r.origin)
  const allLocked = fromCatalog.length > 0 && fromCatalog.every(isLocked)
  const list: PanelAction[] = [
    { label: t.instance.changeVersion, icon: History, disabled: !one?.origin, title: one && !one.origin ? t.instance.localSourceHint : undefined, action: () => (changingVersion.value = one) },
    { label: t.instance.enable, icon: CircleCheck, disabled: !items.some((r) => !r.enabled), action: () => void setEnabled(items, true) },
    { label: t.instance.disable, icon: Ban, disabled: !items.some((r) => r.enabled), action: () => void setEnabled(items, false) },
    { label: t.common.delete, icon: Trash2, danger: true, disabled: !items.length, action: () => (toDelete.value = items) },
    {
      label: t.instance.openHomepage,
      icon: ExternalLink,
      separatorBefore: true,
      disabled: !fromCatalog.length || fromCatalog.length > 10,
      action: () => openHomepages(fromCatalog),
    },
    {
      label: allLocked ? t.updates.unlock : t.updates.lock,
      icon: allLocked ? LockOpen : Lock,
      disabled: !fromCatalog.length,
      action: () => void setLocked(fromCatalog, !allLocked),
    },
  ]
  if (props.kind === 'resourcePack' || props.kind === 'dataPack') {
    list.push({ label: t.compress.action, icon: Archive, disabled: !one?.isDir, title: t.compress.actionHint, action: () => (compressing.value = one) })
  }
  if (props.kind === 'resourcePack') {
    const zip = one && isZipPack(one) ? one : null
    const eligible = items.filter((r) => isZipPack(r) && mismatchOf(r)?.mismatch)
    const target = targetVersion.value
    const instanceId = props.instanceId
    list.push(
      {
        label: packProgress.value ? t.packs.converting(packProgress.value.done, packProgress.value.total) : target ? t.packs.convertTo(target) : t.packs.convert,
        icon: Repeat,
        disabled: packBusy.value || !eligible.length || !target,
        title: t.packs.mismatchHint,
        action: () => target && void convertPacks(eligible, instanceId, target),
      },
      {
        label: t.packs.fixNested,
        icon: PackageCheck,
        disabled: !items.some((r) => r.nestedRoot),
        title: t.packs.fixNestedHint,
        action: () => void fixNested(items.filter((r) => r.nestedRoot)),
      },
      { label: t.packs.repair, icon: Wrench, disabled: packBusy.value || !zip, title: t.packs.repairHint, action: () => zip && void repairPack(zip) },
    )
  }
  return list
})

const panelActions = computed<PanelAction[]>(() => {
  const list: PanelAction[] = [
    { label: t.instance.download[props.kind], icon: Download, primary: true, action: () => (showContent.value = true) },
    { label: checking.value ? t.instance.checking : t.instance.checkUpdates, icon: RefreshCw, busy: checking.value, disabled: checking.value || !!bulk.value || !resources.value.length, action: () => void checkUpdates() },
  ]
  if (updates.value.size) {
    list.push({
      label: bulk.value ? t.updates.updatingAll(bulk.value.done, bulk.value.total) : `${t.updates.updateAll} (${updates.value.size})`,
      icon: ArrowUpFromLine,
      disabled: !!bulk.value,
      action: () => void updateAll(),
    })
  }
  list.push({ label: t.instance.addFile, icon: FilePlus, title: t.instance.addFileHint, action: () => void addFiles() })
  const selection = selectionActions.value
  selection[0] = { ...selection[0]!, separatorBefore: true }
  list.push(...selection)
  list.push({ label: t.instance.exportList, icon: ListOrdered, separatorBefore: true, disabled: !resources.value.length, action: () => (showList.value = true) })
  if (props.kind === 'mod') {
    list.push({
      label: scanning.value ? t.scan.scanning(ratscan.progress!.done, ratscan.progress!.total) : t.scan.scanMods,
      icon: ShieldCheck,
      disabled: scanning.value || !resources.value.length,
      action: () => void scanMods(),
    })
  }
  return list
})
const footerActions = computed<PanelAction[]>(() => [
  { label: t.instance.openFolder, icon: FolderOpen, title: t.instance.folderOf[props.kind], action: () => void tasks.guard(() => api.openContentFolder(props.instanceId, props.kind)) },
  ...(props.kind === 'mod' ? [{ label: t.instance.openConfigs, icon: FolderCog, action: () => void tasks.guard(() => api.openConfigFolder(props.instanceId)) }] : []),
])

const menu = ref<{ x: number; y: number } | null>(null)
function openMenu(r: LocalResource, e: MouseEvent) {
  if (!selected.value.has(r.fileName)) {
    selected.value = new Set([r.fileName])
    anchor = r.fileName
  }
  menu.value = { x: e.clientX, y: e.clientY }
}

const columns: { key: SortKey; label: () => string; class: string }[] = [
  { key: 'name', label: () => t.instance.columns.name, class: '' },
  { key: 'modified', label: () => t.instance.columns.modified, class: 'w-28' },
]
</script>

<template>
  <div ref="listRoot" class="flex flex-col gap-3">
    <p v-if="sharedNote" class="flex items-center gap-2 text-muted">
      <span class="badge badge-accent">{{ t.sharedFolder.badge }}</span>{{ sharedNote }}
    </p>
    <div class="flex items-start gap-3">
      <div class="flex min-w-0 flex-1 flex-col gap-2">
        <div class="flex items-center gap-2">
          <div class="relative max-w-sm flex-1">
            <Search :size="15" class="pointer-events-none absolute top-2.5 left-2.5 text-faint" />
            <input v-model="filter" class="input !pl-8" :placeholder="t.instance.filterPlaceholder" :aria-label="t.instance.filterPlaceholder" />
          </div>
          <span class="text-faint">
            {{ t.instance.counted(resources.length) }}<template v-if="selected.size"> · {{ t.instance.selectedCount(selected.size) }}</template>
          </span>
          <ViewToggle v-model="view" class="ml-auto" />
        </div>

        <p v-if="loading" class="py-10 text-center text-faint">{{ t.common.loading }}</p>
        <EmptyState v-else-if="!visible.length && !resources.length" :title="t.instance.noResources" :hint="t.instance.noResourcesHint">
          <button class="btn btn-primary" @click="showContent = true"><Download :size="15" />{{ t.instance.download[kind] }}</button>
          <button class="btn" @click="addFiles"><FilePlus :size="15" />{{ t.instance.addFile }}</button>
        </EmptyState>
        <p v-else-if="!visible.length" class="py-10 text-center text-faint">{{ t.common.nothingFound }}</p>
        <div
          v-else
          :class="view === 'list' ? 'overflow-hidden rounded-xl border border-line' : ''"
          role="listbox"
          aria-multiselectable="true"
          @dragstart.prevent
        >
          <div v-if="view === 'list'" class="flex items-center gap-3 border-b border-line px-3 py-2 text-[12px] font-semibold text-faint">
            <span class="w-9 shrink-0" />
            <span class="w-9 shrink-0" />
            <button
              v-for="c in columns"
              :key="c.key"
              class="flex shrink-0 items-center gap-1 text-left hover:text-fg"
              :class="c.class || 'min-w-0 flex-1'"
              @click="sortBy(c.key)"
            >
              {{ c.label() }}
              <component :is="sortAsc ? ArrowUp : ArrowDown" v-if="sortKey === c.key" :size="12" />
            </button>
          </div>
          <ul :class="view === 'tiles' ? 'grid grid-cols-[repeat(auto-fill,minmax(250px,1fr))] gap-2.5' : ''">
            <li
              v-for="r in visible"
              :key="r.fileName"
              :data-select-key="r.fileName"
              role="option"
              :aria-selected="selected.has(r.fileName)"
              class="relative flex cursor-default"
              :class="[
                view === 'list' ? 'items-center gap-3 border-b border-line/60 px-3 py-1.5 last:border-b-0' : 'flex-col gap-2 rounded-xl border border-line p-3',
                selected.has(r.fileName) ? (view === 'list' ? 'bg-accent/12' : 'border-accent bg-accent/12') : 'hover:bg-hover',
              ]"
              @click="select(r, $event)"
              @contextmenu.prevent="openMenu(r, $event)"
            >
              <span class="flex shrink-0" :class="view === 'list' ? 'w-9' : 'absolute top-3 right-3'" @click.stop>
                <ToggleSwitch :model-value="r.enabled" :label="t.common.enabled" @update:model-value="setEnabled([r], $event)" />
              </span>
              <img v-if="r.metadata?.icon" :src="r.metadata.icon" alt="" class="pixelated size-9 shrink-0 rounded-md" :class="r.enabled ? '' : 'opacity-50'" />
              <span v-else class="pix flex size-9 shrink-0 items-center justify-center bg-accent/15 font-bold text-accent" :class="r.enabled ? '' : 'opacity-50'">
                {{ displayName(r).charAt(0).toUpperCase() }}
              </span>
              <div class="min-w-0 flex-1" :class="r.enabled ? '' : 'opacity-60'">
                <!-- the badges wrap instead of squeezing the name out or running into the next column -->
                <div class="flex flex-wrap items-center gap-1.5">
                  <span class="max-w-full truncate font-semibold">{{ displayName(r) }}</span>
                  <span v-if="r.metadata?.version" class="badge shrink-0">{{ r.metadata.version }}</span>
                  <span v-if="projectOf(r)" class="badge badge-accent shrink-0">{{ PLATFORM_LABELS[projectOf(r)!.platform] }}</span>
                  <span v-else class="badge shrink-0" :title="t.instance.localSourceHint">{{ t.instance.localSource }}</span>
                  <Lock v-if="isLocked(r)" :size="12" class="shrink-0 text-warn" :title="t.updates.lock" />
                  <button
                    v-if="kind === 'mod' && jarsByName.get(r.fileName)?.scan"
                    class="badge cursor-pointer"
                    :class="badgeClass[badgeOf(jarsByName.get(r.fileName)!.scan!.verdict)]"
                    :title="t.scan.details"
                    @click.stop="scanDetails = jarsByName.get(r.fileName)!"
                  >{{ badgeText[badgeOf(jarsByName.get(r.fileName)!.scan!.verdict)] }}</button>
                  <span v-if="kind === 'mod' && modCompat.byFile[instanceId]?.[r.fileName]" class="badge badge-warn" :title="modCompat.hint(modCompat.byFile[instanceId][r.fileName])">
                    {{ modCompat.label(modCompat.byFile[instanceId][r.fileName]) }}
                  </span>
                  <button
                    v-if="kind === 'mod' && modCompat.byFile[instanceId]?.[r.fileName]?.dependencies.length"
                    class="badge badge-accent cursor-pointer"
                    @click.stop="modCompat.openDependencies(instanceId)"
                  ><Download :size="12" />{{ t.modCompat.downloadDependencies }}</button>
                  <span v-if="kind === 'resourcePack' && mismatchOf(r)?.mismatch" class="badge badge-warn" :title="t.packs.mismatchHint">
                    {{ t.packs.madeFor(mismatchOf(r)!.madeFor ?? '?') }}
                  </span>
                  <span v-if="kind === 'resourcePack' && r.nestedRoot" class="badge badge-warn" :title="t.packs.nestedBadgeHint(r.nestedRoot)">{{ t.packs.nestedBadge }}</span>
                  <button v-if="updates.has(r.fileName)" class="badge badge-accent cursor-pointer" :disabled="!!bulk" :title="t.instance.updateTo" @click.stop="applyUpdate(r)">
                    <ArrowUpCircle :size="12" />{{ updates.get(r.fileName)!.latest.versionNumber }}
                  </button>
                </div>
                <div class="truncate text-[12px] text-faint">
                  {{ plainText(r.fileName) }} · {{ r.isDir ? t.instance.folderItem : formatBytes(r.size) }}<template v-if="r.metadata?.authors.length"> · {{ r.metadata.authors.join(', ') }}</template>
                </div>
              </div>
              <span v-if="view === 'list'" class="w-28 shrink-0 truncate text-[12.5px] text-faint">{{ formatRelative(r.modified) }}</span>
            </li>
          </ul>
        </div>
        <p v-if="packProgress" role="status" class="text-[12px] text-muted">{{ t.packs.convertingFile(packProgress.done, packProgress.total, packProgress.fileName) }}</p>
        <p class="text-[12px] text-faint">{{ t.instance.selectionHint }}</p>
        <p v-if="compatSummary" class="flex items-center gap-1.5 text-[12px]" :class="compatSummary.ok ? 'text-ok' : 'text-warn'">
          <component :is="compatSummary.ok ? CircleCheck : TriangleAlert" :size="13" />{{ compatSummary.text }}
        </p>
      </div>

      <MarqueeBox :box="box" />
      <ActionPanel :actions="panelActions" :footer="footerActions" />
    </div>

    <ContextMenu
      v-if="menu"
      :x="menu.x"
      :y="menu.y"
      :items="selectionActions.map((a) => ({ label: a.label, icon: a.icon, disabled: a.disabled, danger: a.danger, separatorBefore: a.separatorBefore, action: a.action }))"
      @close="menu = null"
    />
    <ConfirmDialog
      v-if="toDelete"
      :title="toDelete.length === 1 ? t.instance.deleteResource : t.instance.deleteResources(toDelete.length)"
      :text="toDelete.map((r) => r.fileName).slice(0, 8).join(', ') + (toDelete.length > 8 ? '…' : '')"
      @confirm="confirmDelete"
      @close="toDelete = null"
    />
    <ScanDetailsDialog v-if="scanDetails" :instance-id="instanceId" :jar="scanDetails" @close="scanDetails = null" />
    <ModalDialog v-if="packResult" :title="packResult.title" size="sm" @close="packResult = null">
      <div class="flex flex-col gap-2">
        <p>{{ t.packs.saved(packResult.savedAs) }}</p>
        <p class="text-muted">{{ packResult.summary }}</p>
        <ul v-if="packResult.warnings.length" class="selectable max-h-48 list-disc overflow-y-auto pl-5 text-[12px] text-warn">
          <li v-for="(warning, i) in packResult.warnings" :key="i">{{ warning }}</li>
        </ul>
      </div>
      <template #footer><button class="btn btn-primary" @click="packResult = null">{{ t.common.close }}</button></template>
    </ModalDialog>
    <ModalDialog v-if="batchPackResult" :title="t.packs.convertTo(batchPackResult.target)" size="sm" @close="batchPackResult = null">
      <div class="selectable flex max-h-96 flex-col gap-3 overflow-y-auto">
        <p>{{ t.packs.batchSummary(batchPackResult.results.filter((entry) => entry.result).length, batchPackResult.results.filter((entry) => entry.error !== undefined).length) }}</p>
        <div v-for="entry in batchPackResult.results" :key="entry.fileName" class="break-words">
          <p class="font-semibold">{{ entry.fileName }}</p>
          <template v-if="entry.result">
            <p>{{ t.packs.saved(entry.result.savedAs) }}</p>
            <p class="text-muted">{{ entry.result.summary }}</p>
            <ul v-if="entry.result.warnings.length" class="list-disc pl-5 text-[12px] text-warn">
              <li v-for="(warning, i) in entry.result.warnings" :key="i">{{ warning }}</li>
            </ul>
          </template>
          <p v-else class="text-warn">{{ t.packs.failed(entry.error ?? '') }}</p>
        </div>
      </div>
      <template #footer><button class="btn btn-primary" @click="batchPackResult = null">{{ t.common.close }}</button></template>
    </ModalDialog>
    <CompressPackDialog v-if="compressing" :instance-id="instanceId" :kind="kind" :resource="compressing" @replaced="packCompressed" @close="compressing = null" />
    <ContentDialog v-if="showContent" :instance-id="instanceId" :kind="kind" @close="closeContent" />
    <ModListDialog v-if="showList" :resources="resources" :title="t.instance.exportList" :file-name="`${instanceId}-${kind}`" @close="showList = false" />
    <ChangeVersionDialog
      v-if="changingVersion"
      :instance-id="instanceId"
      :kind="kind"
      :resource="changingVersion"
      @changed="versionChanged"
      @close="changingVersion = null"
    />
  </div>
</template>

