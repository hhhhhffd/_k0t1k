import { ref, shallowRef } from 'vue'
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
// Like the native workbench, unsent text survives navigation but is not written to disk.
export const workshopMessage = ref('')
export function openModWorkshop(router: Router, request: WorkshopRequest) {
  workshopRequest.value = { ...request }
  return router.push({ name: 'ai', hash: '#workshop' })
}
