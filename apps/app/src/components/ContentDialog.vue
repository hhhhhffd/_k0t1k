<script setup lang="ts">
import { Download, Search, SlidersHorizontal } from '@lucide/vue'
import { computed, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'
import { listContentFilters, listMinecraftVersions } from '../api/commands'
import type { ContentFilterOptions, ContentSort, MinecraftVersion, Platform, SearchHit } from '../api/types'
import { t } from '../i18n'
import { useInstancesStore } from '../stores/instances'
import { useTasksStore } from '../stores/tasks'
import { catalogSorts, emptyCatalogFilters } from '../utils/catalogFilters'
import { formatCount, loaderOf, minecraftVersionOf } from '../utils/format'
import { catalogSources, sharedLoaderIds, useCatalogSearch, type CatalogSource } from '../composables/useCatalogSearch'
import AiCatalogSearch from './AiCatalogSearch.vue'
import CatalogFilters from './CatalogFilters.vue'
import curseforgeLogo from '../assets/brands/curseforge.svg'
import modrinthLogo from '../assets/brands/modrinth.svg'
import ModalDialog from './ModalDialog.vue'
import ProjectDrawer from './ProjectDrawer.vue'
import ProjectIcon from './ProjectIcon.vue'
import SelectMenu from './SelectMenu.vue'

/** Searches Modrinth and CurseForge for content of one kind and installs it into the instance (or one of its worlds). */
const props = defineProps<{ instanceId: string; kind: 'mod' | 'resourcePack' | 'shaderPack' | 'dataPack'; world?: string }>()
const emit = defineEmits<{ close: [] }>()
const store = useInstancesStore()
const tasks = useTasksStore()

const PAGE = 20
const instance = computed(() => store.byId(props.instanceId))
const platform = ref<CatalogSource>('all')
const query = ref('')
// Start with the instance's version and loader, but keep each provider's picks independent.
const defaultLoader = props.kind === 'mod' && instance.value ? loaderOf(instance.value)?.id.toLowerCase() : undefined
const initialFilters = () => ({
  ...emptyCatalogFilters(),
  gameVersion: instance.value ? minecraftVersionOf(instance.value) : '',
  loaders: defaultLoader ? [defaultLoader] : [],
})
const filters = ref({ modrinth: initialFilters(), curseForge: initialFilters() })
const sort = ref<Record<Platform, ContentSort | 'default'>>({ modrinth: 'default', curseForge: 'default' })
const mcVersions = ref<MinecraftVersion[]>([])
const filterPanelId = useId()
const showFilters = ref(window.innerWidth >= 1024)
const options = ref<Partial<Record<Platform, ContentFilterOptions>>>({})
const optionsState = ref<Partial<Record<Platform, 'loading' | 'failed'>>>({})

async function loadOptions(source: Platform) {
  if (options.value[source] || optionsState.value[source] === 'loading') return
  optionsState.value[source] = 'loading'
  try {
    options.value[source] = await listContentFilters(source, props.kind)
    delete optionsState.value[source]
  } catch {
    optionsState.value[source] = 'failed'
  }
}

const { state, hits, reset: resetSearch, run: search, sharedFilters } = useCatalogSearch(props.kind, PAGE)
const selected = ref<SearchHit | null>(null)
const activeSources = computed(() => platform.value === 'all' ? catalogSources : [platform.value])
const scheduled = ref(false)
const loading = computed(() => scheduled.value || activeSources.value.some((source) => state[source].loading))
const total = computed(() => activeSources.value.reduce((sum, source) => sum + state[source].total, 0))
const sharedLoaders = computed(() => (options.value.modrinth?.loaders ?? []).filter((loader) => sharedLoaderIds.includes(loader.id)))
const versionOptions = computed(() => [
  { value: '', label: t.browse.anyVersion },
  ...mcVersions.value.map((v) => ({ value: v.version, label: v.version })),
])
const sortOptions = computed(() => platform.value === 'all' ? [] : catalogSorts[platform.value].map((value) => ({ value, label: t.browse.sorts[value] })))
function run(source: Platform, append = false) {
  const selection = platform.value === 'all' ? sharedFilters(filters.value.modrinth) : filters.value[source]
  void search(source, query.value, selection, platform.value === 'all' ? 'default' : sort.value[source], append)
}
function runAll() {
  activeSources.value.forEach((source) => run(source))
  scheduled.value = false
}

let debounce: ReturnType<typeof setTimeout> | undefined
function reset() {
  resetSearch()
  clearTimeout(debounce)
  selected.value = null
}
watch([query, platform, filters, sort], ([text], [previous]) => {
  reset()
  scheduled.value = true
  debounce = setTimeout(runAll, text === previous ? 0 : 250)
}, { flush: 'sync', deep: true })
watch(platform, (source) => {
  if (source === 'all') filters.value.modrinth.loaders = filters.value.modrinth.gameVersion ? filters.value.modrinth.loaders.filter((id) => sharedLoaderIds.includes(id)) : []
}, { flush: 'sync' })
watch([platform, showFilters], ([source, open]) => {
  if (open) void loadOptions(source === 'all' ? 'modrinth' : source)
}, { immediate: true })
onBeforeUnmount(() => { resetSearch(); clearTimeout(debounce) })

onMounted(async () => {
  runAll()
  const list = await tasks.guard(listMinecraftVersions)
  mcVersions.value = (list ?? []).filter((v) => v.type === 'release')
})
</script>

<template>
  <ModalDialog :title="`${t.content.titles[kind]}${instance ? ` — ${instance.name}` : ''}`" large compact @close="emit('close')">
    <div class="flex shrink-0 flex-wrap items-center gap-2 border-b border-line p-3">
      <div class="flex gap-0.5 rounded-lg border border-line p-0.5" role="group" :aria-label="t.browse.source">
        <button class="btn btn-ghost h-7" :aria-pressed="platform === 'all'" :class="platform === 'all' ? '!bg-accent !text-accent-fg' : ''" @click="platform = 'all'">{{ t.browse.allSources }}</button>
        <button class="btn btn-ghost h-7" :aria-pressed="platform === 'modrinth'" :class="platform === 'modrinth' ? '!bg-accent !text-accent-fg' : ''" @click="platform = 'modrinth'"><img :src="modrinthLogo" alt="" class="size-4" />Modrinth</button>
        <button class="btn btn-ghost h-7" :aria-pressed="platform === 'curseForge'" :class="platform === 'curseForge' ? '!bg-accent !text-accent-fg' : ''" @click="platform = 'curseForge'"><img :src="curseforgeLogo" alt="" class="size-4" />CurseForge</button>
      </div>
      <div class="relative min-w-36 flex-1">
        <Search :size="15" class="pointer-events-none absolute top-2.5 left-2.5 text-faint" />
        <input v-model="query" class="input !pl-8" :placeholder="t.browse.searchPlaceholder" :aria-label="t.common.search" autofocus />
      </div>
      <SelectMenu v-if="platform !== 'all'" :model-value="sort[platform]" class="w-44 max-w-full" :options="sortOptions" :aria-label="t.browse.sortBy" @update:model-value="sort[platform] = $event as ContentSort | 'default'" />
      <button type="button" class="btn" :aria-expanded="showFilters" :aria-controls="filterPanelId" @click="showFilters = !showFilters"><SlidersHorizontal :size="15" />{{ t.browse.filters }}</button>
    </div>
    <AiCatalogSearch :kind="kind" class="border-b border-line px-3 py-1.5" @query="query = $event" />

    <div class="flex min-h-0 flex-col lg:flex-row">
      <aside v-show="showFilters" :id="filterPanelId" class="max-h-[36dvh] shrink-0 overflow-y-auto border-b border-line p-3 lg:max-h-none lg:w-56 lg:border-r lg:border-b-0">
        <div v-if="platform === 'all'" class="flex flex-col gap-3">
          <span class="label">{{ t.browse.gameVersion }}</span>
          <SelectMenu :model-value="filters.modrinth.gameVersion" @update:model-value="filters.modrinth = { ...filters.modrinth, gameVersion: $event, loaders: $event ? filters.modrinth.loaders : [] }" searchable :options="versionOptions" :aria-label="t.browse.gameVersion" />
          <span class="label">{{ t.browse.loader }}</span>
          <p v-if="optionsState.modrinth === 'loading'">{{ t.common.loading }}</p><p v-else-if="optionsState.modrinth === 'failed'" class="text-warn">{{ t.browse.filterOptionsFailed }} <button class="text-accent" @click="loadOptions('modrinth')">{{ t.browse.retry }}</button></p>
          <p v-if="!filters.modrinth.gameVersion" class="text-faint">{{ t.browse.loaderNeedsVersion }}</p>
          <label v-for="loader in sharedLoaders" :key="loader.id" class="flex items-center gap-2 text-muted">
            <input v-model="filters.modrinth.loaders" type="checkbox" :value="loader.id" :disabled="!filters.modrinth.gameVersion" />{{ loader.label }}
          </label>
        </div>
        <CatalogFilters v-else v-model="filters[platform]" :key="platform" :platform="platform" :kind="kind" :options="options[platform]" :version-options="versionOptions" :options-loading="optionsState[platform] === 'loading'" :options-failed="optionsState[platform] === 'failed'" @retry="loadOptions(platform)" />
      </aside>
      <div class="min-h-0 min-w-0 flex-1 overflow-y-auto p-3">
      <p class="mb-2 text-[12px] text-faint">{{ t.browse.results }}: {{ total }}</p>
      <ul class="grid grid-cols-[repeat(auto-fill,minmax(min(420px,100%),1fr))] gap-2">
        <li v-for="hit in hits" :key="`${hit.platform}:${hit.projectId}`">
          <button class="card flex h-full w-full items-start gap-3 p-3 text-left transition-colors hover:border-accent/60" @click="selected = hit">
            <ProjectIcon :hit="hit" :size="52" />
            <div class="min-w-0 flex-1">
              <div class="flex items-baseline gap-2">
                <span class="truncate text-[14.5px] font-semibold">{{ hit.title }}</span>
                <span class="shrink-0 truncate text-[12px] text-muted">{{ t.browse.by }} {{ hit.author }}</span>
              </div>
              <span class="text-[12px] text-faint">{{ hit.platform === 'modrinth' ? 'Modrinth' : 'CurseForge' }}</span><p class="mt-0.5 line-clamp-2 text-muted">{{ hit.description }}</p>
            </div>
            <span class="flex shrink-0 items-center gap-1 text-[12px] text-faint"><Download :size="12" />{{ formatCount(hit.downloads) }}</span>
          </button>
        </li>
      </ul>
      <p v-if="loading" class="py-6 text-center text-faint">{{ t.common.loading }}</p>
      <p v-else-if="!hits.length && !activeSources.some((source) => state[source].failure)" class="py-10 text-center text-faint">{{ t.common.nothingFound }}</p>
      <div v-for="source in activeSources" :key="source" class="mt-3 flex justify-center gap-2">
        <template v-if="state[source].failure">
          <span class="text-warn">{{ t.browse.sourceFailed(source === 'modrinth' ? 'Modrinth' : 'CurseForge') }}</span>
          <button class="btn" @click="run(source, state[source].retryAppend)">{{ t.browse.retrySearch }}</button>
        </template>
        <button v-else-if="!state[source].loading && state[source].hits.length < state[source].total" class="btn" @click="run(source, true)">{{ t.browse.loadMoreSource(source === 'modrinth' ? 'Modrinth' : 'CurseForge') }}</button>
      </div>
      </div>
    </div>

    <template #footer>
      <button class="btn" @click="emit('close')">{{ t.common.close }}</button>
    </template>

    <ProjectDrawer
      v-if="selected"
      :hit="selected"
      :kind="kind"
      :instance-id="instanceId"
      :world="world"
      @close="selected = null"
    />
  </ModalDialog>
</template>
