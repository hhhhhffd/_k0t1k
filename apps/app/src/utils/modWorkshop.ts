import { shallowRef } from 'vue'
import type { Router } from 'vue-router'
import type { LoaderId } from '../api/types'

export interface WorkshopRequest {
  instanceId: string
  targetInstanceId?: string
  fileName?: string
  path?: string
  minecraftVersion: string
  loader: LoaderId | null
}

// A desktop file path is a navigation handoff, not a URL parameter or a saved preference.
export const workshopRequest = shallowRef<WorkshopRequest | null>(null)
// Only the display name is needed for the menu's resume link, never the Java sources.
export const openProjectName = shallowRef<string | null>(null)
export function openModWorkshop(router: Router, request: WorkshopRequest) {
  workshopRequest.value = { ...request }
  return router.push({ name: 'ai', hash: '#workshop' })
}
