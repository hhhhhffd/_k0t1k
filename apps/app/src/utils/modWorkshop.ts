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
  loaderVersion: string
}

// A desktop file path is a navigation handoff, not a URL parameter or a saved preference.
export const workshopRequest = shallowRef<WorkshopRequest | null>(null)
export const workshopRequestSession = shallowRef<string | null>(null)
export function openModWorkshop(router: Router, request: WorkshopRequest) {
  workshopRequestSession.value = null
  workshopRequest.value = { ...request }
  return router.push({ name: 'ai', hash: '#workshop' })
}
