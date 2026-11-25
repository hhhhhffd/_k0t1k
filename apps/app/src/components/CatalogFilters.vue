<script setup lang="ts">
import { computed } from 'vue'
import type { ContentFilterOptions, Platform, ResourceKind } from '../api/types'
import { t } from '../i18n'
import { emptyCatalogFilters, searchDisclosures, type CatalogFilterSelection } from '../utils/catalogFilters'
import SelectMenu, { type SelectOption } from './SelectMenu.vue'

const props = defineProps<{
  platform: Platform
  kind: ResourceKind
  options?: ContentFilterOptions
  versionOptions: SelectOption[]
  optionsLoading: boolean
  optionsFailed: boolean
}>()
const emit = defineEmits<{ retry: [] }>()
const selection = defineModel<CatalogFilterSelection>({ required: true })
const modrinth = computed(() => props.platform === 'modrinth')
const hasEnvironment = computed(() => modrinth.value && (props.kind === 'mod' || props.kind === 'modpack'))
const canFilterLoaders = computed(() => modrinth.value || !!selection.value.gameVersion)
const environments = computed(() => Object.entries(t.browse.environments).map(([value, label]) => ({ value, label })))
const disclosures = Object.keys(searchDisclosures) as (keyof typeof searchDisclosures)[]

const groups = computed(() => {
  const grouped = new Map<string, ContentFilterOptions['categories']>()
  for (const category of props.options?.categories ?? []) {
    const group = category.group?.toLowerCase() || 'categories'
    if (!grouped.has(group)) grouped.set(group, [])
    grouped.get(group)!.push(category)
  }
  return [...grouped].map(([id, entries]) => {
    const children = new Map<string | null, typeof entries>()
    const ids = new Set(entries.map((entry) => entry.id))
    for (const entry of entries) {
      const parent = entry.parentId && ids.has(entry.parentId) ? entry.parentId : null
      if (!children.has(parent)) children.set(parent, [])
      children.get(parent)!.push(entry)
    }
    const ordered: { id: string; label: string; depth: number }[] = []
    const seen = new Set<string>()
    function add(entry: (typeof entries)[number], depth: number) {
      if (seen.has(entry.id)) return
      seen.add(entry.id)
      ordered.push({ id: entry.id, label: entry.label, depth })
      children.get(entry.id)?.forEach((child) => add(child, depth + 1))
    }
    children.get(null)?.forEach((entry) => add(entry, 0))
    entries.forEach((entry) => add(entry, 0))
    const labels = t.browse.categoryGroups as Record<string, string>
    return { id, label: labels[id] ?? id, options: ordered }
  })
})

function updateVersion(gameVersion: string) {
  selection.value = { ...selection.value, gameVersion, loaders: gameVersion || modrinth.value ? selection.value.loaders : [] }
}
function toggle<K extends 'categories' | 'loaders' | 'disclosures'>(key: K, id: CatalogFilterSelection[K][number]) {
  const values: readonly string[] = selection.value[key]
  selection.value = { ...selection.value, [key]: values.includes(id) ? values.filter((value) => value !== id) : [...values, id] }
}
</script>

<template>
  <div class="flex flex-col gap-3" :aria-label="t.browse.filters">
    <div class="flex items-center justify-between gap-2">
      <span class="font-semibold">{{ t.browse.filters }}</span>
      <button type="button" class="text-[12px] text-accent" @click="selection = emptyCatalogFilters()">{{ t.browse.resetFilters }}</button>
    </div>
    <div class="flex flex-col gap-1">
      <span class="label">{{ t.browse.gameVersion }}</span>
      <SelectMenu :model-value="selection.gameVersion" searchable :options="versionOptions" :aria-label="t.browse.gameVersion" @update:model-value="updateVersion" />
    </div>
    <p v-if="optionsLoading" class="text-[12px] text-faint" role="status">{{ t.common.loading }}</p>
    <div v-else-if="optionsFailed" class="text-[12px] text-warn" role="status">
      {{ t.browse.filterOptionsFailed }} <button type="button" class="text-accent" @click="emit('retry')">{{ t.browse.retry }}</button>
    </div>
    <details v-if="options?.loaders.length" class="border-t border-line pt-2.5">
      <summary class="cursor-pointer font-medium">{{ t.browse.loader }}<span v-if="selection.loaders.length" class="ml-1 text-faint">({{ selection.loaders.length }})</span></summary>
      <p v-if="!canFilterLoaders" class="mt-2 text-[12px] text-faint">{{ t.browse.loaderNeedsVersion }}</p>
      <div v-else class="mt-2 flex max-h-40 flex-col gap-1 overflow-y-auto">
        <label v-for="loader in options.loaders" :key="loader.id" class="flex items-center gap-2 text-muted">
          <input type="checkbox" class="accent-accent" :checked="selection.loaders.includes(loader.id)" :disabled="!modrinth && selection.loaders.length >= 5 && !selection.loaders.includes(loader.id)" @change="toggle('loaders', loader.id)" />
          {{ loader.label }}
        </label>
      </div>
    </details>
    <details v-for="group in groups" :key="group.id" class="border-t border-line pt-2.5">
      <summary class="cursor-pointer font-medium">{{ group.label }}<span v-if="selection.categories.length" class="ml-1 text-faint">({{ group.options.filter((category) => selection.categories.includes(category.id)).length }})</span></summary>
      <div class="mt-2 flex max-h-48 flex-col gap-1 overflow-y-auto">
        <label v-for="category in group.options" :key="category.id" class="flex items-start gap-2 text-muted" :style="{ paddingInlineStart: `${Math.min(category.depth, 4) * 10}px` }">
          <input type="checkbox" class="mt-0.5 accent-accent" :checked="selection.categories.includes(category.id)" :disabled="!modrinth && selection.categories.length >= 10 && !selection.categories.includes(category.id)" @change="toggle('categories', category.id)" />
          {{ category.label }}
        </label>
      </div>
    </details>
    <template v-if="modrinth">
      <div v-if="hasEnvironment" class="flex flex-col gap-1 border-t border-line pt-2.5">
        <span class="label">{{ t.browse.environment }}</span>
        <SelectMenu :model-value="selection.environment" :options="environments" :aria-label="t.browse.environment" @update:model-value="selection = { ...selection, environment: $event as CatalogFilterSelection['environment'] }" />
      </div>
      <label class="flex items-center gap-2 text-muted">
        <input type="checkbox" class="accent-accent" :checked="selection.openSource" @change="selection = { ...selection, openSource: !selection.openSource }" />
        {{ t.browse.openSource }}
      </label>
      <details class="border-t border-line pt-2.5">
        <summary class="cursor-pointer font-medium">{{ t.browse.advanced }}<span v-if="selection.disclosures.length" class="ml-1 text-faint">({{ selection.disclosures.length }})</span></summary>
        <div class="mt-2 flex flex-col gap-1">
          <label v-for="disclosure in disclosures" :key="disclosure" class="flex items-start gap-2 text-muted">
            <input type="checkbox" class="mt-0.5 accent-accent" :checked="selection.disclosures.includes(disclosure)" @change="toggle('disclosures', disclosure)" />
            {{ t.browse.disclosures[disclosure] }}
          </label>
        </div>
      </details>
    </template>
  </div>
</template>
