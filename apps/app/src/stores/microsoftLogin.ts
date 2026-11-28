import { reactive } from 'vue'
import { cancelMicrosoftLogin, finishMicrosoftLogin, onMicrosoftLoginStage, startMicrosoftLogin } from '../api/commands'
import type { DeviceCodeInfo, LoginStage } from '../api/types'
import { openExternal } from '../utils/external'
import { useSettingsStore } from './settings'

export const microsoftLogin = reactive({
  status: 'idle' as 'idle' | 'pending' | 'cancelling' | 'done' | 'failed',
  device: null as DeviceCodeInfo | null,
  stage: 'waiting' as LoginStage,
  error: '',
  browserError: '',
  signedInName: '',
  started: 0,
})

let cancelled = false
let flow: Promise<void> | undefined

export function startMicrosoftFlow() {
  if (flow) return
  cancelled = false
  Object.assign(microsoftLogin, { status: 'pending', device: null, stage: 'waiting', error: '', browserError: '', signedInName: '', started: 0 })
  flow = run().finally(() => { flow = undefined })
}

async function run() {
  let off: (() => void) | undefined
  try {
    off = await onMicrosoftLoginStage((stage) => { microsoftLogin.stage = stage })
    if (cancelled) return
    const device = await startMicrosoftLogin()
    if (cancelled) {
      try {
        await cancelMicrosoftLogin()
      } catch (e) {
        microsoftLogin.error = String(e)
        microsoftLogin.status = 'failed'
      }
      return
    }
    microsoftLogin.device = device
    microsoftLogin.started = Date.now()
    void openExternal(device.verificationUri).catch((e) => { microsoftLogin.browserError = String(e) })
    const account = await finishMicrosoftLogin()
    await useSettingsStore().load()
    microsoftLogin.signedInName = account.name
    microsoftLogin.stage = 'done'
    microsoftLogin.status = 'done'
  } catch (e) {
    if (!cancelled) {
      microsoftLogin.error = String(e)
      microsoftLogin.status = 'failed'
    }
  } finally {
    off?.()
    if (microsoftLogin.status === 'cancelling') microsoftLogin.status = 'idle'
  }
}

export async function cancelMicrosoftFlow() {
  if (!flow || microsoftLogin.status !== 'pending') return
  cancelled = true
  microsoftLogin.status = 'cancelling'
  try {
    if (microsoftLogin.device) await cancelMicrosoftLogin()
    await flow
    return (microsoftLogin.status as string) === 'idle'
  } catch (e) {
    microsoftLogin.error = String(e)
    if ((microsoftLogin.status as string) === 'cancelling') {
      cancelled = false
      microsoftLogin.status = 'pending'
    }
    return false
  }
}
