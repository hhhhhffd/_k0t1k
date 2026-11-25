import type { ContentSort, Platform } from '../api/types'

export const catalogSorts: Record<Platform, (ContentSort | 'default')[]> = {
  modrinth: ['default', 'relevance', 'downloads', 'follows', 'newest', 'updated'],
  curseForge: ['default', 'relevance', 'popularity', 'updated', 'downloads', 'name'],
}

const searchEnvironments = {
  any: [],
  client: ['client_and_server', 'client_only', 'client_only_server_optional', 'singleplayer_only', 'server_only_client_optional', 'client_or_server', 'client_or_server_prefers_both'],
  server: ['client_and_server', 'server_only', 'server_only_client_optional', 'dedicated_server_only', 'client_only_server_optional', 'client_or_server', 'client_or_server_prefers_both'],
  both: ['client_and_server', 'client_only_server_optional', 'server_only_client_optional', 'client_or_server', 'client_or_server_prefers_both'],
}

export const searchDisclosures = {
  ai: ['ai_content', 'ai_content_code', 'ai_content_assets', 'ai_content_text'],
  aiFunctionality: ['ai_functionality'],
  ads: ['advertisements'],
  flashing: ['epilepsy_triggers'],
  system: ['system_interactions'],
  telemetry: ['telemetry', 'telemetry_opt_in', 'telemetry_opt_out', 'telemetry_always_active'],
  paid: ['paid_features'],
  archived: ['archived'],
}

export interface CatalogFilterSelection {
  gameVersion: string
  loaders: string[]
  categories: string[]
  environment: keyof typeof searchEnvironments
  openSource: boolean
  disclosures: (keyof typeof searchDisclosures)[]
}

export function emptyCatalogFilters(): CatalogFilterSelection {
  return { gameVersion: '', loaders: [], categories: [], environment: 'any', openSource: false, disclosures: [] }
}

export function catalogSearchCriteria(platform: Platform, filter: CatalogFilterSelection, sort: ContentSort | 'default') {
  return {
    platform,
    gameVersion: filter.gameVersion || undefined,
    searchLoaders: filter.loaders,
    categories: filter.categories,
    sort: sort === 'default' ? undefined : sort,
    ...(platform === 'modrinth' ? {
      openSource: filter.openSource || undefined,
      environments: searchEnvironments[filter.environment],
      excludedDisclosures: filter.disclosures.flatMap((id) => searchDisclosures[id]),
    } : {}),
  }
}
