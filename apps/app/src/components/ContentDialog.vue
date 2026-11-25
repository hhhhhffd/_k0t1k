<script setup lang="ts">
import { Download, Search, SlidersHorizontal } from '@lucide/vue'
import { computed, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'
import { listContentFilters, listMinecraftVersions, searchContent } from '../api/commands'
import type { ContentFilterOptions, ContentSort, MinecraftVersion, Platform, SearchHit } from '../api/types'
import { t } from '../i18n'
import { useInstancesStore } from '../stores/instances'
import { useTasksStore } from '../stores/tasks'
import { catalogSearchCriteria, catalogSorts, emptyCatalogFilters } from '../utils/catalogFilters'
import { errorMessage, formatCount, loaderOf, minecraftVersionOf } from '../utils/format'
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
const platform = ref<Platform>('modrinth')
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

const hits = ref<SearchHit[]>([])
const total = ref(0)
const loading = ref(false)
const selected = ref<SearchHit | null>(null)
const failure = ref<'unavailable' | 'search' | null>(null)
const retryAppend = ref(false)

const versionOptions = computed(() => [
  { value: '', label: t.browse.anyVersion },
  ...mcVersions.value.map((v) => ({ value: v.version, label: v.version })),
])
const sortOptions = computed(() => catalogSorts[platform.value].map((value) => ({ value, label: t.browse.sorts[value] })))
const criteria = computed(() => catalogSearchCriteria(platform.value, filters.value[platform.value], sort.value[platform.value]))

let requestSeq = 0
async function run(append = false) {
  const seq = ++requestSeq
  loading.value = true
  failure.value = null
  try {
    const result = await searchContent({
      ...criteria.value,
      kind: props.kind,
      query: query.value,
      offset: append ? hits.value.length : 0,
      limit: PAGE,
    })
    if (seq !== requestSeq) return
    hits.value = append ? [...hits.value, ...result.hits] : result.hits
    total.value = result.totalHits
  } catch (error) {
    if (seq !== requestSeq) return
    failure.value = errorMessage(error) === 'CurseForge unavailable: this build has no CurseForge API key' ? 'unavailable' : 'search'
    retryAppend.value = append
  } finally {
    if (seq === requestSeq) loading.value = false
  }
}

let debounce: ReturnType<typeof setTimeout> | undefined
function reset() {
  ++requestSeq
  clearTimeout(debounce)
  hits.value = []
  total.value = 0
  selected.value = null
  failure.value = null
  loading.value = true
}
watch([query, criteria], ([text], [previous]) => {
  reset()
  debounce = setTimeout(() => void run(), text === previous ? 0 : 250)
}, { flush: 'sync' })
watch([platform, showFilters], ([source, open]) => {
  if (open) void loadOptions(source)
}, { immediate: true })
onBeforeUnmount(() => {
  ++requestSeq
  clearTimeout(debounce)
})

onMounted(async () => {
  void run()
  const list = await tasks.guard(listMinecraftVersions)
  mcVersions.value = (list ?? []).filter((v) => v.type === 'release')
})
</script>

<template>
  <ModalDialog :title="`${t.content.titles[kind]}${instance ? ` — ${instance.name}` : ''}`" large compact @close="emit('close')">
    <div class="flex shrink-0 flex-wrap items-center gap-2 border-b border-line p-3">
      <div class="flex gap-0.5 rounded-lg border border-line p-0.5" role="group">
        <button class="btn btn-ghost h-7" :aria-pressed="platform === 'modrinth'" :class="platform === 'modrinth' ? '!bg-accent !text-accent-fg' : ''" @click="platform = 'modrinth'"><img :src="modrinthLogo" alt="" class="size-4" />Modrinth</button>
        <button class="btn btn-ghost h-7" :aria-pressed="platform === 'curseForge'" :class="platform === 'curseForge' ? '!bg-accent !text-accent-fg' : ''" @click="platform = 'curseForge'"><img :src="curseforgeLogo" alt="" class="size-4" />CurseForge</button>
      </div>
      <div class="relative min-w-36 flex-1">
        <Search :size="15" class="pointer-events-none absolute top-2.5 left-2.5 text-faint" />
        <input v-model="query" class="input !pl-8" :placeholder="t.browse.searchPlaceholder" :aria-label="t.common.search" autofocus />
      </div>
      <SelectMenu :model-value="sort[platform]" class="w-44 max-w-full" :options="sortOptions" :aria-label="t.browse.sortBy" @update:model-value="sort[platform] = $event as ContentSort | 'default'" />
      <button type="button" class="btn" :aria-expanded="showFilters && failure !== 'unavailable'" :aria-controls="filterPanelId" :disabled="failure === 'unavailable'" @click="showFilters = !showFilters"><SlidersHorizontal :size="15" />{{ t.browse.filters }}</button>
    </div>

    <div class="flex min-h-0 flex-col lg:flex-row">
      <aside v-show="showFilters && failure !== 'unavailable'" :id="filterPanelId" class="max-h-[36dvh] shrink-0 overflow-y-auto border-b border-line p-3 lg:max-h-none lg:w-56 lg:border-r lg:border-b-0">
        <CatalogFilters v-model="filters[platform]" :key="platform" :platform="platform" :kind="kind" :options="options[platform]" :version-options="versionOptions" :options-loading="optionsState[platform] === 'loading'" :options-failed="optionsState[platform] === 'failed'" @retry="loadOptions(platform)" />
      </aside>
      <div class="min-h-0 min-w-0 flex-1 overflow-y-auto p-3">
      <p class="mb-2 text-[12px] text-faint">{{ t.browse.results }}: {{ total }}</p>
      <ul class="grid grid-cols-[repeat(auto-fill,minmax(min(420px,100%),1fr))] gap-2">
        <li v-for="hit in hits" :key="hit.projectId">
          <button class="card flex h-full w-full items-start gap-3 p-3 text-left transition-colors hover:border-accent/60" @click="selected = hit">
            <ProjectIcon :hit="hit" :size="52" />
            <div class="min-w-0 flex-1">
              <div class="flex items-baseline gap-2">
                <span class="truncate text-[14.5px] font-semibold">{{ hit.title }}</span>
                <span class="shrink-0 truncate text-[12px] text-muted">{{ t.browse.by }} {{ hit.author }}</span>
              </div>
              <p class="mt-0.5 line-clamp-2 text-muted">{{ hit.description }}</p>
            </div>
            <span class="flex shrink-0 items-center gap-1 text-[12px] text-faint"><Download :size="12" />{{ formatCount(hit.downloads) }}</span>
          </button>
        </li>
      </ul>
      <p v-if="loading" class="py-6 text-center text-faint">{{ t.common.loading }}</p>
      <div v-else-if="failure" class="flex flex-col items-center gap-3 py-6 text-center" role="alert">
        <p class="text-muted">{{ failure === 'unavailable' ? t.browse.curseforgeUnavailable : t.browse.searchFailed }}</p>
        <button v-if="failure === 'unavailable'" class="btn" @click="platform = 'modrinth'">{{ t.browse.openModrinth }}</button>
        <button v-else class="btn" @click="run(retryAppend)">{{ t.browse.retrySearch }}</button>
      </div>
      <p v-else-if="!hits.length" class="py-10 text-center text-faint">{{ t.common.nothingFound }}</p>
      <div v-if="!loading && !failure && hits.length < total" class="mt-3 flex justify-center">
        <button class="btn" @click="run(true)">{{ t.browse.loadMore }}</button>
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
