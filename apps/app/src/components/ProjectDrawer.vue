<script setup lang="ts">
import { ArrowUpRight, Download, ExternalLink, ShieldAlert, TriangleAlert, X } from '@lucide/vue'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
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
import SelectMenu from './SelectMenu.vue'
import ToggleSwitch from './ToggleSwitch.vue'

const props = defineProps<{ hit: SearchHit; kind: LocalResourceKind; instanceId: string; world?: string }>()
const emit = defineEmits<{ close: [] }>()
const store = useInstancesStore()
const tasks = useTasksStore()
const ratscan = useRatscanStore()
const packs = usePacksStore()

const versions = ref<ProjectVersion[]>([])
const loading = ref(true)
const target = ref(props.instanceId || store.instances[0]?.id || '')
const busy = ref<string | null>(null)
const installedIds = ref(new Set<string>())
const project = ref<Project | null>(null)
const projectLoading = ref(true)
const projectError = ref(false)
const unresolved = ref<string[]>([])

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

let loadSeq = 0
async function loadVersions() {
  const seq = ++loadSeq
  loading.value = true
  const filter = showAll.value ? {} : requirement.value
  const result = (await tasks.guard(() => getProjectVersions(props.hit.platform, props.hit.projectId, filter))) ?? []
  if (seq !== loadSeq) return // the target or the toggle changed while loading
  versions.value = result
  loading.value = false
}

onMounted(() => {
  // capture, so Escape closes only the drawer and not the dialog it was opened from
  window.addEventListener('keydown', onKey, true)
  void loadVersions()
  void loadProject()
})
// the modpack filter is fixed for the drawer's lifetime, so only the target and the toggle matter
watch([target, showAll], () => void loadVersions())

async function loadWorlds() {
  if (!isDatapack.value) return
  const list = (await tasks.guard(() => listWorlds(target.value))) ?? []
  worldOptions.value = list.map((w) => ({ value: w.dirName, label: w.name === w.dirName ? w.name : `${w.name} (${w.dirName})` }))
  if (!worldOptions.value.some((w) => w.value === targetWorld.value)) targetWorld.value = worldOptions.value[0]?.value ?? ''
}
onMounted(loadWorlds)
watch(target, loadWorlds)
onBeforeUnmount(() => window.removeEventListener('keydown', onKey, true))
function onKey(e: KeyboardEvent) {
  if (e.key !== 'Escape') return
  e.stopPropagation()
  emit('close')
}

async function install(v: ProjectVersion) {
  busy.value = v.id
  unresolved.value = []
  const kind = props.kind
  const instanceId = target.value
  const report = await tasks.guard(() =>
    kind === 'dataPack' ? installDatapack(instanceId, targetWorld.value, v) : installVersion(instanceId, v, kind),
  )
  if (report) {
    unresolved.value = report.unresolvedDependencies
    tasks.showBlocked(report.blocked, instanceId)
    const installed = report.installed.find((i) => !i.isDependency)
    if (installed) {
      installedIds.value = new Set(installedIds.value).add(v.id)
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
    <div class="anim-fade fixed inset-0 z-[55] bg-black/50" @mousedown="emit('close')" />
    <aside class="anim-slide fixed top-0 right-0 bottom-0 z-[55] flex w-[clamp(480px,34vw,820px)] max-w-full flex-col border-l border-line bg-surface shadow-[var(--shadow-pop)]" role="dialog" :aria-label="hit.title">
      <header class="flex items-start gap-3 border-b border-line p-4">
        <ProjectIcon :hit="hit" :size="56" />
        <div class="min-w-0 flex-1">
          <h2 class="truncate text-[17px] font-bold">{{ hit.title }}</h2>
          <p class="text-muted">{{ t.browse.by }} {{ hit.author }} · {{ formatCount(hit.downloads) }} {{ t.browse.downloads }}</p>
          <div class="mt-1.5 flex flex-wrap gap-1">
            <span class="badge badge-accent">{{ hit.platform === 'modrinth' ? 'Modrinth' : 'CurseForge' }}</span>
            <span v-for="c in hit.categories" :key="c" class="badge">{{ c }}</span>
          </div>
        </div>
        <button class="btn btn-ghost btn-icon" :aria-label="t.common.close" @click="emit('close')"><X :size="16" /></button>
      </header>

      <div class="flex flex-col gap-3 border-b border-line p-4">
        <p class="text-muted">{{ hit.description }}</p>
        <div class="flex flex-col gap-1">
          <span class="label">{{ t.browse.target }}</span>
          <SelectMenu v-model="target" :options="targetOptions" :disabled="!store.instances.length" :aria-label="t.browse.target" />
          <span v-if="!store.instances.length" class="text-warn">{{ t.browse.noInstance }}</span>
        </div>
        <div v-if="isDatapack" class="flex flex-col gap-1">
          <span class="label">{{ t.browse.targetWorld }}</span>
          <SelectMenu v-model="targetWorld" :options="worldOptions" :disabled="!worldOptions.length" :aria-label="t.browse.targetWorld" />
          <span v-if="!worldOptions.length" class="text-warn">{{ t.browse.noWorlds }}</span>
        </div>
      </div>

      <div class="min-h-0 flex-1 overflow-y-auto p-4">
        <section class="mb-5">
          <p v-if="projectLoading" class="text-faint" role="status">{{ t.common.loading }}</p>
          <div v-else-if="projectError" class="flex items-center gap-2 text-warn" role="alert">
            <span>{{ t.browse.projectError }}</span>
            <button class="btn h-7" @click="loadProject">{{ t.browse.retry }}</button>
          </div>
          <template v-else-if="project">
            <details v-if="description && description !== hit.description" class="mb-3">
              <summary class="cursor-pointer font-medium">{{ t.browse.description }}</summary>
              <p class="mt-2 whitespace-pre-wrap break-words text-muted">{{ description }}</p>
            </details>
            <button v-if="website" class="btn" @click="tasks.guard(() => openExternal(website!))"><ExternalLink :size="14" />{{ t.browse.openProject }}</button>
            <div v-if="gallery.length" class="mt-3">
              <h4 class="section-title mb-2">{{ t.browse.screenshots }}</h4>
              <div class="flex gap-2 overflow-x-auto">
                <img v-for="url in gallery" :key="url" :src="url" :alt="t.browse.screenshots" loading="lazy" referrerpolicy="no-referrer" class="max-h-48 max-w-full rounded-md object-contain" />
              </div>
            </div>
          </template>
        </section>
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
                :disabled="!selectedFile(v) || busy !== null || !target || (isDatapack && !targetWorld)"
                @click="install(v)"
              >
                <Download :size="14" />{{ installedIds.has(v.id) ? t.browse.installed : t.browse.install }}
              </button>
            </div>
            <p v-if="selectedFile(v)?.url === null" class="mt-2 flex items-start gap-1.5 rounded-md bg-warn/10 p-2 text-[12px] text-warn">
              <ShieldAlert :size="14" class="mt-px shrink-0" />
              <span>{{ t.browse.blocked }}. {{ t.browse.blockedHint }}</span>
            </p>
          </li>
        </ul>
      </div>
      <footer class="border-t border-line p-3 text-[12px] text-faint"><ArrowUpRight :size="12" class="inline" /> {{ hit.slug }}</footer>
    </aside>
  </Teleport>
</template>
