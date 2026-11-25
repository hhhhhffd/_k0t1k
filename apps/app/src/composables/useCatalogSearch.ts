import { computed, reactive } from 'vue'
import { searchContent } from '../api/commands'
import type { ContentSort, Platform, ResourceKind, SearchHit } from '../api/types'
import { catalogSearchCriteria, emptyCatalogFilters, type CatalogFilterSelection } from '../utils/catalogFilters'

export type CatalogSource = 'all' | Platform
export const sharedLoaderIds = ['fabric', 'quilt', 'forge', 'neoforge']
export const catalogSources: Platform[] = ['modrinth', 'curseForge']

export function useCatalogSearch(kind: ResourceKind, pageSize: number) {
  const state = reactive(Object.fromEntries(catalogSources.map((source) => [source, {
    hits: [] as SearchHit[], total: 0, loading: false, failure: false, retryAppend: false,
  }])) as Record<Platform, { hits: SearchHit[]; total: number; loading: boolean; failure: boolean; retryAppend: boolean }>)
  let sequence = 0
  const hits = computed(() => catalogSources.flatMap((source) => state[source].hits))
  function reset() {
    sequence++
    for (const source of catalogSources) Object.assign(state[source], { hits: [], total: 0, loading: false, failure: false, retryAppend: false })
  }
  async function run(source: Platform, query: string, filters: CatalogFilterSelection, sort: ContentSort | 'default', append = false) {
    const seq = sequence
    const entry = state[source]
    if (entry.loading) return
    entry.loading = true
    entry.failure = false
    entry.retryAppend = append
    try {
      const result = await searchContent({ ...catalogSearchCriteria(source, filters, sort), kind, query, offset: append ? entry.hits.length : 0, limit: pageSize })
      if (seq !== sequence) return
      entry.hits = append ? [...entry.hits, ...result.hits] : result.hits
      entry.total = result.totalHits
    } catch {
      if (seq === sequence) entry.failure = true
    } finally {
      if (seq === sequence) entry.loading = false
    }
  }
  function sharedFilters(filters: CatalogFilterSelection) {
    return { ...emptyCatalogFilters(), gameVersion: filters.gameVersion, loaders: filters.loaders }
  }
  return { state, hits, reset, run, sharedFilters }
}
