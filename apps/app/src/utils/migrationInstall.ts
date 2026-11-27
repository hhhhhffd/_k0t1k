import { getProjectVersions, installVersion } from '../api/commands'
import type { InstallReport, LoaderId } from '../api/types'

export interface MigratorCandidate {
  platform: 'modrinth' | 'curseforge'
  projectId: string
  versionId: string
  fileName: string
}

/** Revalidate the plugin's suggestion against the catalog and the chosen target before installing. */
export async function installMigratorCandidate(
  instanceId: string,
  candidate: MigratorCandidate,
  target: { minecraftVersion: string; loader: LoaderId },
): Promise<InstallReport> {
  const platform = candidate.platform === 'curseforge' ? 'curseForge' : 'modrinth'
  const versions = await getProjectVersions(platform, candidate.projectId, { gameVersion: target.minecraftVersion, loader: target.loader })
  const version = versions.find((v) => v.platform === platform && v.projectId === candidate.projectId && v.id === candidate.versionId
    && v.gameVersions.includes(target.minecraftVersion) && v.loaders.includes(target.loader))
  if (!version) throw new Error('The suggested version is no longer available for this Minecraft version and loader.')
  return installVersion(instanceId, version, 'mod')
}
