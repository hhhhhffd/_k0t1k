import type { ProjectVersion } from '../api/types'

/** Compare selected root versions and their required, pinned catalog dependencies. */
export function pinnedConflicts(versions: ProjectVersion[]): string[] {
  const pins = new Map<string, string>()
  const conflicts: string[] = []
  function pin(platform: string, project: string, version: string) {
    const key = `${platform}:${project}`
    const existing = pins.get(key)
    if (existing && existing !== version) conflicts.push(`${key}: ${existing} / ${version}`)
    else pins.set(key, version)
  }
  for (const root of versions) pin(root.platform, root.projectId, root.id)
  for (const root of versions) for (const dep of root.dependencies) {
    if (dep.kind !== 'required' || !dep.versionId) continue
    if (!dep.projectId) conflicts.push(`${root.projectId}: ${dep.versionId} (project ID unavailable)`)
    else pin(root.platform, dep.projectId, dep.versionId)
  }
  return [...new Set(conflicts)]
}
