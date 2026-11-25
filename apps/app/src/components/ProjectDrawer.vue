<script setup lang="ts">
import { ArrowUpRight, Download, ExternalLink, ShieldAlert, TriangleAlert, X } from '@lucide/vue'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { getProject, getProjectVersions, installDatapack, installVersion, listWorlds } from '../api/commands'
import type { LocalResourceKind, Project, ProjectVersion, SearchHit, VersionFile, VersionFilter } from '../api/types'
import { t } from '../i18n'
import { useInstancesStore } from '../stores/instances'
import { usePacksStore } from '../stores/packs'
import { useRatscanStore } from '../stores/ratscan'
import { useTasksStore } from '../stores/tasks'
import { openExternal } from '../utils/external'
import { formatBytes, formatCount, formatDate, LOADER_LABELS, loaderOf, minecraftVersionOf } from '../utils/format'
import ProjectIcon from './ProjectIcon.vue'
import ProjectMarkdown from './ProjectMarkdown.vue'
import SelectMenu from './SelectMenu.vue'
import ToggleSwitch from './ToggleSwitch.vue'

const props = defineProps<{ hit: SearchHit; kind: LocalResourceKind; instanceId: string; world?: string }>()
const emit = defineEmits<{ close: [] }>()
const store = useInstancesStore()
const tasks = useTasksStore()
const ratscan = useRatscanStore()
const packs = usePacksStore()

const versions = ref<ProjectVersion[]>([])
const compatibleVersions = ref<ProjectVersion[]>([])
const loading = ref(true)
const versionsError = ref(false)
const target = ref(props.instanceId || store.instances[0]?.id || '')
const busy = ref<string | null>(null)
const installedIds = ref(new Set<string>())
const project = ref<Project | null>(null)
const projectLoading = ref(true)
const projectError = ref(false)
const unresolved = ref<string[]>([])
const tab = ref<'description' | 'gallery' | 'download'>('description')
const dialog = ref<HTMLElement | null>(null)
const selectedImage = ref<string | null>(null)
const failedImages = ref(new Set<string>())
let previousFocus: HTMLElement | null = null

function imageFailed(url: string) {
  failedImages.value = new Set(failedImages.value).add(url)
}


function safeHttps(url: string | null | undefined): string | null {
  if (!url) return null
  try {
    const parsed = new URL(url)
    return parsed.protocol === 'https:' && !parsed.username && !parsed.password ? parsed.href : null
  } catch {
    return null
  }
}

const website = computed(() => safeHttps(project.value?.websiteUrl))
const gallery = computed(() => [...new Set((project.value?.gallery ?? []).map(safeHttps).filter((url): url is string => url !== null))])
const description = computed(() => {
  const current = project.value
  if (!current?.body || current.platform !== 'curseForge') return current?.body || current?.description

  // A template's fragment is inert. Only its text is rendered, never the provider's DOM.
  const template = document.createElement('template')
  template.innerHTML = current.body
  template.content.querySelectorAll('script, style, noscript, iframe, object, embed').forEach((node) => node.remove())
  template.content.querySelectorAll('li').forEach((node) => node.prepend('• '))
  template.content.querySelectorAll('br, p, div, li, h1, h2, h3, h4, h5, h6, tr').forEach((node) => node.append('\n'))
  return template.content.textContent?.trim() || current.description
})

function selectedFile(version: ProjectVersion): VersionFile | undefined {
  return version.files.find((file) => file.primary) ?? version.files[version.files.length - 1]
}

async function loadProject() {
  projectLoading.value = true
  projectError.value = false
  try {
    project.value = await getProject(props.hit.platform, props.hit.projectId)
  } catch {
    projectError.value = true
  } finally {
    projectLoading.value = false
  }
}

// A data pack lives in one world of the target instance, so that world is chosen too.
const isDatapack = computed(() => props.kind === 'dataPack')
const worldOptions = ref<{ value: string; label: string }[]>([])
const worldsLoading = ref(false)
const targetWorld = ref(props.world ?? '')
const showAll = ref(false)
const targetOptions = computed(() => store.instances.map((i) => ({ value: i.id, label: i.name })))

/** What a version must match to be installable into the target instance */
const requirement = computed<VersionFilter>(() => {
  const inst = store.byId(target.value)
  if (!inst) return {}
  // resource packs and shaders do not depend on a loader
  return { gameVersion: minecraftVersionOf(inst), loader: props.kind === 'mod' ? loaderOf(inst)?.id : undefined }
})

function mismatch(v: ProjectVersion): string | null {
  const { gameVersion, loader } = requirement.value
  const reasons: string[] = []
  if (gameVersion && !v.gameVersions.includes(gameVersion)) reasons.push(gameVersion)
  if (loader && !v.loaders.includes(loader)) reasons.push(LOADER_LABELS[loader])
  return reasons.length ? reasons.join(', ') : null
}

const quickVersion = computed(() => {
  const { gameVersion, loader } = requirement.value
  if (!target.value || !gameVersion || (props.kind === 'mod' && !loader) || loading.value || versionsError.value) return undefined
  return compatibleVersions.value
    .filter((v) => v.releaseType === 'release' && !mismatch(v))
    .filter((v) => Number.isFinite(Date.parse(v.published)))
    .reduce<ProjectVersion | undefined>((latest, v) => !latest || Date.parse(v.published) > Date.parse(latest.published) ? v : latest, undefined)
})
const installKey = (versionId: string, instanceId = target.value, world = targetWorld.value) =>
  `${instanceId}\u0000${isDatapack.value ? world : ''}\u0000${versionId}`
const quickFile = computed(() => quickVersion.value && selectedFile(quickVersion.value))
const quickInstalled = computed(() => !!quickVersion.value && installedIds.value.has(installKey(quickVersion.value.id)))

let loadSeq = 0
async function loadVersions() {
  const seq = ++loadSeq
  loading.value = true
  versionsError.value = false
  const filter = { ...requirement.value }
  const result = await tasks.guard(() => getProjectVersions(props.hit.platform, props.hit.projectId, filter))
  const all = showAll.value && result ? await tasks.guard(() => getProjectVersions(props.hit.platform, props.hit.projectId, {})) : result
  if (seq !== loadSeq) return
  versionsError.value = !result || !all
  compatibleVersions.value = result ?? []
  versions.value = all ?? []
  loading.value = false
}

onMounted(() => {
  // capture, so Escape closes only the drawer and not the dialog it was opened from
  previousFocus = document.activeElement as HTMLElement | null
  window.addEventListener('keydown', onKey, true)
  void nextTick(() => dialog.value?.focus())
  void loadVersions()
  void loadProject()
})
// the modpack filter is fixed for the drawer's lifetime, so only the target and the toggle matter
watch([target, showAll], () => void loadVersions(), { flush: 'sync' })

let worldsSeq = 0
async function loadWorlds() {
  if (!isDatapack.value) return
  const seq = ++worldsSeq
  worldsLoading.value = true
  worldOptions.value = []
  const list = (await tasks.guard(() => listWorlds(target.value))) ?? []
  if (seq !== worldsSeq) return
  worldOptions.value = list.map((w) => ({ value: w.dirName, label: w.name === w.dirName ? w.name : `${w.name} (${w.dirName})` }))
  if (!worldOptions.value.some((w) => w.value === targetWorld.value)) targetWorld.value = worldOptions.value[0]?.value ?? ''
  worldsLoading.value = false
}
onMounted(loadWorlds)
watch(target, loadWorlds, { flush: 'sync' })
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKey, true)
  previousFocus?.focus()
})
function onKey(e: KeyboardEvent) {
  if (e.key === 'Escape') {
    // Let an open select menu handle Escape before closing the project window.
    if ((e.target as HTMLElement | null)?.getAttribute('aria-expanded') === 'true') return
    e.preventDefault()
    e.stopImmediatePropagation()
    if (selectedImage.value) selectedImage.value = null
    else emit('close')
  } else if (e.key === 'Tab' && dialog.value) {
    const controls = [...dialog.value.querySelectorAll<HTMLElement>('button:not(:disabled), a[href], input:not(:disabled), select:not(:disabled), [tabindex]:not([tabindex="-1"])')].filter((el) => el.getClientRects().length)
    if (!controls.length) { e.preventDefault(); return }
    const first = controls[0]!
    const last = controls[controls.length - 1]!
    if (e.shiftKey && (document.activeElement === first || document.activeElement === dialog.value)) { e.preventDefault(); last.focus() }
    else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus() }
  }
}

async function install(v: ProjectVersion) {
  busy.value = v.id
  unresolved.value = []
  const kind = props.kind
  const instanceId = target.value
  const world = targetWorld.value
  const report = await tasks.guard(() =>
    kind === 'dataPack' ? installDatapack(instanceId, world, v) : installVersion(instanceId, v, kind),
  )
  if (report) {
    unresolved.value = report.unresolvedDependencies
    if (unresolved.value.length) tab.value = 'download'
    tasks.showBlocked(report.blocked, instanceId)
    const installed = report.installed.find((i) => !i.isDependency)
    if (installed) {
      installedIds.value = new Set(installedIds.value).add(installKey(v.id, instanceId, world))
      tasks.toast(t.browse.installedOk(installed.fileName), 'ok')
    }
    const added = report.installed.map((i) => i.fileName)
    if (kind === 'mod') ratscan.scanAdded(instanceId, added)
    else if (kind === 'resourcePack') void packs.offerConversion(instanceId, added)
  }
  busy.value = null
}

const releaseLabel = { release: t.browse.release, beta: t.browse.beta, alpha: t.browse.alpha }
const releaseClass = { release: 'badge-accent', beta: '', alpha: '' }
</script>

<template>
  <Teleport to="body">
    <div class="anim-fade fixed inset-0 z-[55] flex items-center justify-center bg-black/50 p-3 sm:p-8" @mousedown.self="emit('close')">
    <aside ref="dialog" class="card anim-pop flex max-h-[min(82dvh,850px)] w-[min(1100px,90vw)] max-w-full flex-col overflow-hidden bg-surface shadow-[var(--shadow-pop)]" role="dialog" aria-modal="true" :aria-label="hit.title" tabindex="-1">
      <header class="flex shrink-0 flex-wrap items-start gap-3 border-b border-line p-4">
        <ProjectIcon :hit="hit" :size="56" />
        <div class="min-w-0 flex-1">
          <h2 class="truncate text-[17px] font-bold">{{ hit.title }}</h2>
          <p class="text-muted">{{ t.browse.by }} {{ hit.author }} · {{ formatCount(hit.downloads) }} {{ t.browse.downloads }}</p>
          <div class="mt-1.5 flex flex-wrap gap-1">
            <span class="badge badge-accent">{{ hit.platform === 'modrinth' ? 'Modrinth' : 'CurseForge' }}</span>
            <span v-for="c in hit.categories" :key="c" class="badge">{{ c }}</span>
          </div>
        </div>
        <div class="order-1 flex w-full flex-wrap items-center gap-2 sm:order-none sm:w-auto sm:flex-col sm:items-end">
          <button v-if="quickFile?.url === null && safeHttps(quickFile.downloadPage)" class="btn btn-primary" :disabled="busy !== null || (isDatapack && (worldsLoading || !targetWorld))" @click="tasks.guard(() => openExternal(safeHttps(quickFile?.downloadPage)!))">
            <ExternalLink :size="14" />{{ t.browse.blockedLink }}
          </button>
          <button v-else class="btn btn-primary" :disabled="!quickVersion || !quickFile?.url || quickInstalled || busy !== null || (isDatapack && (worldsLoading || !targetWorld))" @click="quickVersion && install(quickVersion)">
            <Download :size="14" />{{ quickInstalled ? t.browse.installed : t.browse.installLatest }}
          </button>
          <span class="max-w-64 truncate text-[12px] text-faint" role="status" :title="quickVersion?.name">
            {{ loading ? t.common.loading : versionsError ? t.browse.versionsError : quickVersion ? quickVersion.name : t.browse.noStableVersion }}
          </span>
          <button class="max-w-64 truncate text-[12px] text-muted" @click="tab = 'download'">{{ targetOptions.find((option) => option.value === target)?.label || t.browse.noInstance }}<template v-if="isDatapack && targetWorld"> · {{ targetWorld }}</template></button>
          <button v-if="!quickVersion || (isDatapack && !targetWorld) || (quickFile?.url === null && !safeHttps(quickFile.downloadPage))" class="text-[12px] text-accent" @click="tab = 'download'">{{ t.browse.versions }}</button>
        </div>
        <button class="btn btn-ghost btn-icon shrink-0" :aria-label="t.common.close" @click="emit('close')"><X :size="16" /></button>
      </header>

      <nav class="flex shrink-0 gap-1 border-b border-line px-4" :aria-label="hit.title">
        <button v-for="item in (['description', 'gallery', 'download'] as const)" :key="item" class="border-b-2 px-3 py-3 font-medium" :class="tab === item ? 'border-accent text-accent' : 'border-transparent text-muted'" :aria-current="tab === item ? 'page' : undefined" @click="tab = item">{{ t.browse.projectTabs[item] }}</button>
      </nav>
      <div class="min-h-0 overflow-y-auto p-4 sm:p-5">
        <template v-if="tab !== 'download'">
          <p v-if="projectLoading" class="text-faint" role="status">{{ t.common.loading }}</p>
          <div v-else-if="projectError" class="flex items-center gap-2 text-warn" role="alert">
            <span>{{ t.browse.projectError }}</span>
            <button class="btn h-7" @click="loadProject">{{ t.browse.retry }}</button>
          </div>
          <template v-else-if="tab === 'description'">
            <ProjectMarkdown v-if="description && project?.platform !== 'curseForge'" :source="description" />
            <p v-else class="whitespace-pre-wrap break-words text-muted">{{ description || hit.description }}</p>
            <button v-if="website" class="btn mt-4" @click="tasks.guard(() => openExternal(website!))"><ExternalLink :size="14" />{{ t.browse.openProject }}</button>
          </template>
          <template v-else>
            <p v-if="!gallery.length" class="text-faint">{{ t.browse.emptyGallery }}</p>
            <template v-else>
              <div v-if="selectedImage" class="mb-4 flex flex-col items-center gap-2 rounded-md bg-raised p-2">
                <img v-if="!failedImages.has(selectedImage)" :src="selectedImage" :alt="t.browse.screenshots" referrerpolicy="no-referrer" class="max-h-[45vh] max-w-full object-contain" @error="imageFailed(selectedImage!)" />
                <p v-else class="text-warn" role="alert">{{ t.browse.imageError }}</p>
                <button class="btn" @click="selectedImage = null">{{ t.common.close }}</button>
              </div>
              <div class="grid grid-cols-2 gap-2 sm:grid-cols-3">
                <button v-for="url in gallery" :key="url" class="card overflow-hidden bg-raised" :aria-label="t.browse.viewImage" @click="selectedImage = url">
                  <img v-if="!failedImages.has(url)" :src="url" :alt="t.browse.screenshots" loading="lazy" referrerpolicy="no-referrer" class="aspect-video w-full object-cover" @error="imageFailed(url)" />
                  <span v-else class="flex aspect-video items-center justify-center p-2 text-warn">{{ t.browse.imageError }}</span>
                </button>
              </div>
            </template>
          </template>
        </template>
        <template v-else>
          <div class="mb-4 flex flex-wrap gap-3">
            <div class="flex min-w-48 flex-1 flex-col gap-1">
              <span class="label">{{ t.browse.target }}</span>
              <SelectMenu v-model="target" :options="targetOptions" :disabled="!store.instances.length" :aria-label="t.browse.target" />
              <span v-if="!store.instances.length" class="text-warn">{{ t.browse.noInstance }}</span>
            </div>
            <div v-if="isDatapack" class="flex min-w-48 flex-1 flex-col gap-1">
              <span class="label">{{ t.browse.targetWorld }}</span>
              <SelectMenu v-model="targetWorld" :options="worldOptions" :disabled="!worldOptions.length" :aria-label="t.browse.targetWorld" />
              <span v-if="!worldOptions.length" class="text-warn">{{ t.browse.noWorlds }}</span>
            </div>
          </div>
        <div v-if="unresolved.length" class="mb-4 rounded-md bg-warn/10 p-3 text-warn" role="alert">
          <p>{{ t.browse.unresolved }}</p>
          <ul class="list-inside list-disc break-words"><li v-for="name in unresolved" :key="name">{{ name }}</li></ul>
        </div>
        <div class="mb-2 flex items-center gap-3">
          <h3 class="section-title mr-auto">{{ t.browse.versions }}</h3>
          <label v-if="requirement.gameVersion || requirement.loader" class="flex items-center gap-2 text-muted">
            <ToggleSwitch v-model="showAll" :label="t.browse.showAllVersions" />
            {{ t.browse.showAllVersions }}
          </label>
        </div>
        <p v-if="!showAll && (requirement.gameVersion || requirement.loader)" class="mb-2 text-[12px] text-faint">
          {{ t.browse.filteredFor([requirement.gameVersion, requirement.loader ? LOADER_LABELS[requirement.loader] : ''].filter(Boolean).join(' · ')) }}
        </p>
        <p v-if="loading" class="text-faint">{{ t.common.loading }}</p>
        <p v-else-if="versionsError" class="text-warn" role="alert">{{ t.browse.versionsError }} <button class="text-accent" @click="loadVersions">{{ t.browse.retry }}</button></p>
        <p v-else-if="!versions.length" class="text-faint">{{ t.browse.noVersions }}</p>
        <ul v-else class="flex flex-col gap-2">
          <li v-for="v in versions" :key="v.id" class="card bg-raised p-3">
            <div class="flex items-center gap-2">
              <span class="min-w-0 flex-1 truncate font-semibold">{{ v.name }}</span>
              <span v-if="mismatch(v)" class="badge border-danger/50 bg-danger/15 text-danger" :title="t.browse.incompatibleHint">
                <TriangleAlert :size="12" />{{ t.browse.incompatible(mismatch(v) as string) }}
              </span>
              <span class="badge" :class="releaseClass[v.releaseType]">{{ releaseLabel[v.releaseType] }}</span>
            </div>
            <div class="mt-1 flex flex-wrap gap-1">
              <span v-for="g in v.gameVersions" :key="g" class="badge">{{ g }}</span>
              <span v-for="l in v.loaders" :key="l" class="badge">{{ l }}</span>
            </div>
            <div class="mt-2 flex items-center gap-2">
              <span class="min-w-0 flex-1 truncate text-[12px] text-faint">
                {{ selectedFile(v)?.filename }} · {{ formatBytes(selectedFile(v)?.size ?? 0) }} · {{ formatDate(v.published) }}
              </span>
              <template v-if="selectedFile(v)?.url === null">
                <button v-if="safeHttps(selectedFile(v)?.downloadPage)" class="btn h-7" @click="tasks.guard(() => openExternal(safeHttps(selectedFile(v)?.downloadPage)!))">
                  <ExternalLink :size="14" />{{ t.browse.blockedLink }}
                </button>
              </template>
              <button
                v-else
                class="btn btn-primary h-7"
                :disabled="!selectedFile(v) || busy !== null || !target || (isDatapack && (worldsLoading || !targetWorld))"
                @click="install(v)"
              >
                <Download :size="14" />{{ installedIds.has(installKey(v.id)) ? t.browse.installed : t.browse.install }}
              </button>
            </div>
            <p v-if="selectedFile(v)?.url === null" class="mt-2 flex items-start gap-1.5 rounded-md bg-warn/10 p-2 text-[12px] text-warn">
              <ShieldAlert :size="14" class="mt-px shrink-0" />
              <span>{{ t.browse.blocked }}. {{ t.browse.blockedHint }}</span>
            </p>
          </li>
        </ul>
        </template>
      </div>
      <footer class="shrink-0 border-t border-line p-3 text-[12px] text-faint"><ArrowUpRight :size="12" class="inline" /> {{ hit.slug }}</footer>
    </aside>
    </div>
  </Teleport>
</template>
