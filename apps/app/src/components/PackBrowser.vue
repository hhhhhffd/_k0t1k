<script lang="ts">
import type { Instance } from '../api/types'

export type PackPlatform = 'catalog' | 'ftb'

/** What the new-instance dialog installs when OK is pressed on a pack page. */
export interface PackChoice {
  title: string
  install: (name: string, group: string) => Promise<Instance | undefined>
}
</script>

<script setup lang="ts">
import { Download, Search, SlidersHorizontal } from '@lucide/vue'
import { computed, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'
import { ftbPackVersions, ftbSearchPacks, getProjectVersions, listContentFilters, listMinecraftVersions } from '../api/commands'
import type { ContentFilterOptions, ContentSort, Platform, FtbPack, FtbVersion, ProjectVersion, SearchHit } from '../api/types'
import { t } from '../i18n'
import { useInstancesStore } from '../stores/instances'
import { useTasksStore } from '../stores/tasks'
import { catalogSorts, emptyCatalogFilters } from '../utils/catalogFilters'
import { formatCount, LOADER_LABELS } from '../utils/format'
import { catalogSources, sharedLoaderIds, useCatalogSearch, type CatalogSource } from '../composables/useCatalogSearch'
import AiCatalogSearch from './AiCatalogSearch.vue'
import CatalogFilters from './CatalogFilters.vue'
import ProjectIcon from './ProjectIcon.vue'
import SelectMenu from './SelectMenu.vue'

const props = defineProps<{ platform: PackPlatform }>()
const choice = defineModel<PackChoice | null>({ required: true })
const store = useInstancesStore()
const tasks = useTasksStore()

/** Modrinth/CurseForge hits and FTB packs in one shape. */
interface PackItem {
  id: string
  title: string
  author: string
  description: string
  iconUrl: string | null
  downloads: number
  hit?: SearchHit
}
interface PackVersion {
  id: string
  label: string
  hint: string
  install: (name: string, group: string) => Promise<Instance | undefined>
}

const PAGE = 30
const query = ref('')
const items = ref<PackItem[]>([])
const loading = ref(false)
const selected = ref<PackItem | null>(null)
const versions = ref<PackVersion[]>([])
const versionId = ref('')
const loadingVersions = ref(false)
const filters = ref(emptyCatalogFilters())
const sort = ref<ContentSort | 'default'>('default')
const filterPanelId = useId()
const showFilters = ref(false)
const filterOptions = ref<ContentFilterOptions>()
const filterOptionsState = ref<'loading' | 'failed'>()
const versionChoices = ref<{ value: string; label: string }[]>([])
const source = ref<CatalogSource>('all')
const catalog = useCatalogSearch('modpack', PAGE)
const activeSources = computed(() => source.value === 'all' ? catalogSources : [source.value])
const sortOptions = computed(() => source.value !== 'all' ? catalogSorts[source.value].map((value) => ({ value, label: t.browse.sorts[value] })) : [])
const sharedLoaders = computed(() => (filterOptions.value?.loaders ?? []).filter((loader) => sharedLoaderIds.includes(loader.id)))
const gameVersionOptions = computed(() => [{ value: '', label: t.browse.anyVersion }, ...versionChoices.value])

const sourceFilters = { modrinth: emptyCatalogFilters(), curseForge: emptyCatalogFilters() }
const sourceSorts: Record<Platform, ContentSort | 'default'> = { modrinth: 'default', curseForge: 'default' }
let optionsSeq = 0
async function loadOptions() {
  if (filterOptions.value || filterOptionsState.value === 'loading') return
  const seq = ++optionsSeq
  const provider = source.value === 'all' ? 'modrinth' : source.value
  filterOptionsState.value = 'loading'
  try {
    const options = await listContentFilters(provider, 'modpack')
    if (seq !== optionsSeq) return
    filterOptions.value = options
    filterOptionsState.value = undefined
  } catch {
    if (seq === optionsSeq) filterOptionsState.value = 'failed'
  }
}
watch(source, (next, previous) => {
  if (previous !== 'all') {
    sourceFilters[previous] = { ...filters.value }
    sourceSorts[previous] = sort.value
  }
  ++optionsSeq
  filterOptions.value = undefined
  filterOptionsState.value = undefined
  const common = { gameVersion: filters.value.gameVersion, loaders: !filters.value.gameVersion && next !== 'modrinth' ? [] : filters.value.loaders.filter((id) => sharedLoaderIds.includes(id)) }
  filters.value = { ...(next === 'all' ? emptyCatalogFilters() : sourceFilters[next]), ...common }
  sort.value = next === 'all' ? 'default' : sourceSorts[next]
  if (showFilters.value) void loadOptions()
}, { flush: 'sync' })
watch(showFilters, (open) => {
  if (!open) return
  void loadOptions()
  if (!versionChoices.value.length) void tasks.guard(listMinecraftVersions).then((list) => {
    versionChoices.value = (list ?? []).filter((version) => version.type === 'release').map((version) => ({ value: version.version, label: version.version }))
  })
})
const fromHit = (hit: SearchHit): PackItem => ({
  id: `${hit.platform}:${hit.projectId}`, title: hit.title, author: hit.author, description: hit.description, iconUrl: hit.iconUrl, downloads: hit.downloads, hit,
})
const fromFtb = (p: FtbPack): PackItem => ({
  id: String(p.id), title: p.name, author: p.authors.join(', '), description: p.summary, iconUrl: p.iconUrl, downloads: p.installs,
})
const releaseLabel: Record<string, string> = { release: t.browse.release, beta: t.browse.beta, alpha: t.browse.alpha }

function versionOfProject(v: ProjectVersion): PackVersion {
  return {
    id: v.id,
    label: v.versionNumber || v.name,
    hint: [releaseLabel[v.releaseType], v.gameVersions[0], v.loaders.map((l) => LOADER_LABELS[l]).join('/')].filter(Boolean).join(' · '),
    install: (name, group) => tasks.guard(() => store.installModpack(v, name, group)),
  }
}
function versionOfFtb(packId: number, v: FtbVersion): PackVersion {
  return {
    id: String(v.id),
    label: v.name,
    hint: [releaseLabel[v.type] ?? v.type, v.minecraftVersion, v.loader ? LOADER_LABELS[v.loader.id] : ''].filter(Boolean).join(' · '),
    install: (name, group) => tasks.guard(() => store.installFtbPack(packId, v.id, name, group)),
  }
}

let searchSeq = 0
async function run(append = false, provider?: Platform) {
  const seq = ++searchSeq
  if (props.platform === 'ftb') {
    loading.value = true
    const next = (await tasks.guard(() => ftbSearchPacks(query.value.trim())))?.map(fromFtb)
    if (seq !== searchSeq) return
    loading.value = false
    items.value = next ?? []
    return
  }
  const sources = provider ? [provider] : activeSources.value
  loading.value = false
  await Promise.all(sources.map((s) => catalog.run(s, query.value, source.value === 'all' ? catalog.sharedFilters(filters.value) : filters.value, source.value === 'all' ? 'default' : sort.value, append)))
}
const displayedItems = computed(() => props.platform === 'ftb' ? items.value : catalog.hits.value.map(fromHit))
let versionSeq = 0
let debounce: ReturnType<typeof setTimeout> | undefined
watch([query, filters, sort, source], ([text], [previous]) => {
  ++searchSeq
  catalog.reset()
  ++versionSeq
  selected.value = null
  versions.value = []
  versionId.value = ''
  choice.value = null
  items.value = []
  loading.value = true
  clearTimeout(debounce)
  debounce = setTimeout(() => void run(), text === previous ? 0 : 300)
}, { flush: 'sync', deep: true })
onBeforeUnmount(() => {
  ++searchSeq
  ++optionsSeq
  catalog.reset()
  ++versionSeq
  clearTimeout(debounce)
})
onMounted(() => void run())

async function select(item: PackItem) {
  const seq = ++versionSeq
  selected.value = item
  versions.value = []
  versionId.value = ''
  choice.value = null
  loadingVersions.value = true
  let list: PackVersion[] | undefined
  if (props.platform === 'ftb') {
    const packId = Number(item.id)
    list = (await tasks.guard(() => ftbPackVersions(packId)))?.map((v) => versionOfFtb(packId, v))
  } else {
    const hit = item.hit!
    const { gameVersion, loaders } = filters.value
    list = (await tasks.guard(() => getProjectVersions(hit.platform, hit.projectId, { gameVersion: gameVersion || undefined })))
      ?.filter((version) => !loaders.length || version.loaders.some((loader) => loaders.includes(loader.toLowerCase())))
      .map(versionOfProject)
  }
  if (seq !== versionSeq) return
  loadingVersions.value = false
  versions.value = list ?? []
  versionId.value = versions.value[0]?.id ?? ''
}

const versionOptions = computed(() => versions.value.map((v) => ({ value: v.id, label: v.label, hint: v.hint })))
watch(versionId, (id) => {
  const version = versions.value.find((v) => v.id === id)
  choice.value = version && selected.value ? { title: selected.value.title, install: version.install } : null
})
</script>

<template>
  <div class="flex min-h-0 flex-1 flex-col gap-3">
    <div class="flex shrink-0 flex-wrap items-center gap-2">
      <div class="relative min-w-36 flex-1">
        <Search :size="15" class="pointer-events-none absolute top-2.5 left-2.5 text-faint" />
        <input v-model="query" class="input !pl-8" :placeholder="t.create.packSearch" :aria-label="t.common.search" />
      </div>
      <template v-if="platform === 'catalog'">
        <SelectMenu v-model="source" class="w-36" :options="[{ value: 'all', label: t.browse.allSources }, { value: 'modrinth', label: 'Modrinth' }, { value: 'curseForge', label: 'CurseForge' }]" :aria-label="t.browse.source" />
        <SelectMenu v-if="source !== 'all'" :model-value="sort" class="w-44" :options="sortOptions" :aria-label="t.browse.sortBy" @update:model-value="sort = $event as ContentSort | 'default'" />
        <button type="button" class="btn" :aria-expanded="showFilters" :aria-controls="filterPanelId" @click="showFilters = !showFilters"><SlidersHorizontal :size="15" />{{ t.browse.filters }}</button>
      </template>
    </div>
    <AiCatalogSearch v-if="platform === 'catalog'" kind="modpack" @query="query = $event" />
    <div v-if="platform === 'catalog'" v-show="showFilters" :id="filterPanelId" class="card max-h-[32dvh] shrink-0 overflow-y-auto p-3">
      <div v-if="source === 'all'" class="flex flex-wrap items-center gap-3">
        <span class="label">{{ t.browse.gameVersion }}</span><SelectMenu :model-value="filters.gameVersion" @update:model-value="filters = { ...filters, gameVersion: $event, loaders: $event ? filters.loaders : [] }" searchable class="w-40" :options="gameVersionOptions" :aria-label="t.browse.gameVersion" />
        <span class="label">{{ t.browse.loader }}</span>
        <span v-if="filterOptionsState === 'loading'">{{ t.common.loading }}</span><span v-else-if="filterOptionsState === 'failed'" class="text-warn">{{ t.browse.filterOptionsFailed }} <button class="text-accent" @click="loadOptions">{{ t.browse.retry }}</button></span>
        <span v-if="!filters.gameVersion" class="text-faint">{{ t.browse.loaderNeedsVersion }}</span>
        <label v-for="loader in sharedLoaders" :key="loader.id" class="flex items-center gap-1"><input v-model="filters.loaders" type="checkbox" :value="loader.id" :disabled="!filters.gameVersion" />{{ loader.label }}</label>
      </div>
      <CatalogFilters v-else v-model="filters" :platform="source" kind="modpack" :options="filterOptions" :version-options="gameVersionOptions" :options-loading="filterOptionsState === 'loading'" :options-failed="filterOptionsState === 'failed'" @retry="loadOptions" />
    </div>
    <div class="flex min-h-0 flex-1 gap-3">
      <ul class="min-h-0 min-w-0 flex-1 overflow-y-auto rounded-lg border border-line bg-base p-1">
        <li v-for="item in displayedItems" :key="item.id">
          <button
            class="flex w-full items-center gap-3 rounded-md p-2 text-left"
            :class="selected?.id === item.id ? 'bg-accent/20' : 'hover:bg-hover'"
            @click="select(item)"
          >
            <ProjectIcon :hit="{ iconUrl: item.iconUrl, title: item.title, slug: item.id }" :size="40" />
            <span class="min-w-0 flex-1">
              <span class="block truncate font-semibold" :class="selected?.id === item.id ? 'text-accent' : ''">{{ item.title }}</span>
              <span class="block truncate text-[12px] text-muted">{{ item.hit ? (item.hit.platform === 'modrinth' ? 'Modrinth' : 'CurseForge') + ' · ' : '' }}{{ item.description }}</span>
            </span>
            <span class="flex shrink-0 items-center gap-1 text-[12px] text-faint"><Download :size="12" />{{ formatCount(item.downloads) }}</span>
          </button>
        </li>
        <li v-if="loading || (platform === 'catalog' && activeSources.some((s) => catalog.state[s].loading))" class="p-4 text-center text-faint">{{ t.common.loading }}</li>
        <li v-else-if="!displayedItems.length && (platform === 'ftb' || !activeSources.some((s) => catalog.state[s].failure))" class="p-4 text-center text-faint">{{ t.common.nothingFound }}</li>
        <template v-if="platform === 'catalog'">
          <li v-for="s in activeSources" :key="s" class="p-2 text-center">
            <template v-if="catalog.state[s].failure"><span class="text-warn">{{ t.browse.sourceFailed(s === 'modrinth' ? 'Modrinth' : 'CurseForge') }}</span> <button class="btn" @click="run(catalog.state[s].retryAppend, s)">{{ t.browse.retrySearch }}</button></template>
            <button v-else-if="!catalog.state[s].loading && catalog.state[s].hits.length < catalog.state[s].total" class="btn" @click="run(true, s)">{{ t.browse.loadMoreSource(s === 'modrinth' ? 'Modrinth' : 'CurseForge') }}</button>
          </li>
        </template>
      </ul>

      <aside class="flex w-[38%] min-w-64 shrink-0 flex-col gap-3 overflow-y-auto rounded-lg border border-line bg-surface p-4">
        <template v-if="selected">
          <div class="flex items-center gap-3">
            <ProjectIcon :hit="{ iconUrl: selected.iconUrl, title: selected.title, slug: selected.id }" :size="56" />
            <div class="min-w-0">
              <h3 class="text-[16px] font-bold">{{ selected.title }}</h3>
              <p v-if="selected.author" class="text-[12px] text-muted">{{ t.browse.by }} {{ selected.author }}</p>
            </div>
          </div>
          <p class="text-muted selectable">{{ selected.description }}</p>
          <div class="mt-auto flex flex-col gap-1">
            <span class="label">{{ t.create.packVersion }}</span>
            <p v-if="loadingVersions" class="text-faint">{{ t.common.loading }}</p>
            <p v-else-if="!versions.length" class="text-warn">{{ t.browse.noVersions }}</p>
            <SelectMenu v-else v-model="versionId" searchable :options="versionOptions" :aria-label="t.create.packVersion" />
          </div>
        </template>
        <p v-else class="m-auto text-center text-faint">{{ t.create.pickPack }}</p>
      </aside>
    </div>
  </div>
</template>
