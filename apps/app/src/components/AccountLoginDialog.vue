<script lang="ts">
import { ref as sharedRef } from 'vue'
// Only the local attempt is shared across remounts, never the login, password or second factor.
let reservation: Promise<number> | null = null
let completion: Promise<void> | null = null
const busy = sharedRef(false)
const cancellingElyby = sharedRef(false)
const elybySaved = sharedRef(0)
</script>

<script setup lang="ts">
import { Check, Copy, ExternalLink, X } from '@lucide/vue'
import { computed, onBeforeUnmount, onMounted, ref, toRef, watch } from 'vue'
import { beginElybyLogin, cancelElybyLogin, elybyLogin } from '../api/commands'
import { cancelMicrosoftFlow, microsoftLogin, startMicrosoftFlow } from '../stores/microsoftLogin'
import { t } from '../i18n'
import { useSettingsStore } from '../stores/settings'
import { openExternal } from '../utils/external'
import ModalDialog from './ModalDialog.vue'

const props = defineProps<{ kind: 'microsoft' | 'elyby' }>()
const emit = defineEmits<{ close: [] }>()

const store = useSettingsStore()
const elybyError = ref('')
const error = computed(() => props.kind === 'microsoft' ? microsoftLogin.error : elybyError.value)

// Microsoft: the backend returns the device code at once and then waits until it is entered.
const device = toRef(microsoftLogin, 'device')
const copied = ref(false)
let closed = false
let closeTimer: ReturnType<typeof setTimeout> | undefined

const STEPS = ['waiting', 'microsoft', 'xbox', 'minecraft', 'profile'] as const
const stage = toRef(microsoftLogin, 'stage')
const signedInName = toRef(microsoftLogin, 'signedInName')
const codeConfirmed = computed(() => stage.value !== 'waiting')
const stepIndex = computed(() => (stage.value === 'done' ? STEPS.length : STEPS.indexOf(stage.value)))

function stepState(index: number): 'done' | 'active' | 'failed' | 'pending' {
  if (index < stepIndex.value) return 'done'
  if (index > stepIndex.value) return 'pending'
  return error.value ? 'failed' : 'active'
}

// Elapsed time since the code was shown; stops when the sign-in ends either way.
const elapsed = ref(0)
const clock = computed(() => `${String(Math.floor(elapsed.value / 60)).padStart(2, '0')}:${String(elapsed.value % 60).padStart(2, '0')}`)
let timer: ReturnType<typeof setInterval> | undefined
async function copyCode() {
  if (!device.value) return
  try {
    await navigator.clipboard.writeText(device.value.userCode)
    copied.value = true
    setTimeout(() => (copied.value = false), 1500)
  } catch {
    // no clipboard access: the code stays visible for typing
  }
}

async function cancelSignIn() {
  if (props.kind === 'elyby') return cancelElybyAttempt()
  if (microsoftLogin.status === 'pending') {
    const cancelled = await cancelMicrosoftFlow()
    if (!closed && cancelled) emit('close')
  } else if (microsoftLogin.status === 'idle' || microsoftLogin.status === 'failed') emit('close')
}

async function openPage() {
  if (!device.value) return
  microsoftLogin.browserError = ''
  try { await openExternal(device.value.verificationUri) } catch (e) { microsoftLogin.browserError = String(e) }
}

// ely.by: login and password, then the two-factor code when the account has one.
const username = ref('')
const password = ref('')
const totp = ref('')
const needsTotp = ref(false)
watch(elybySaved, () => { if (props.kind === 'elyby') closeElyby() })

function closeElyby() {
  if (closed) return
  closed = true
  password.value = ''; totp.value = ''
  emit('close')
}

async function submitElyby(start: Promise<number>) {
  let awaitingCode = false
  try {
    const id = await start
    if (cancellingElyby.value || reservation !== start) return
    const result = await elybyLogin(id, username.value, password.value, needsTotp.value ? totp.value : null)
    if (reservation !== start) return
    awaitingCode = result.twoFactorRequired
    if (awaitingCode) needsTotp.value = true
    else { await store.load(); elybySaved.value++ }
  } catch (e) {
    if (reservation === start) elybyError.value = String(e)
  } finally {
    if (reservation === start && !cancellingElyby.value) {
      busy.value = false; completion = null
      if (!awaitingCode) reservation = null
    }
  }
}
function signInElyby() {
  if (busy.value || cancellingElyby.value) return
  elybyError.value = ''; busy.value = true
  reservation ??= beginElybyLogin()
  completion = submitElyby(reservation)
}
async function cancelElybyAttempt() {
  if (cancellingElyby.value) return
  if (!reservation) return closeElyby()
  cancellingElyby.value = true
  const id = await reservation.catch(() => null) // If reserve failed, no POST could have been sent.
  try {
    if (id !== null && !await cancelElybyLogin(id)) await completion // A committed save still wins.
    reservation = null; completion = null; busy.value = false
    closeElyby()
  } catch (e) {
    elybyError.value = String(e)
  } finally { cancellingElyby.value = false }
}

watch(() => microsoftLogin.status, (status) => {
  if (props.kind === 'microsoft' && status === 'done') {
    closeTimer = setTimeout(() => emit('close'), 800)
  }
})
onMounted(() => {
  if (props.kind !== 'microsoft') return
  if (microsoftLogin.status === 'idle' || microsoftLogin.status === 'done') startMicrosoftFlow()
  timer = setInterval(() => {
    if (microsoftLogin.started && microsoftLogin.status === 'pending') elapsed.value = Math.floor((Date.now() - microsoftLogin.started) / 1000)
  }, 1000)
})
onBeforeUnmount(() => {
  closed = true
  clearInterval(timer)
  clearTimeout(closeTimer)
})
</script>

<template>
  <ModalDialog :title="kind === 'microsoft' ? t.account.msTitle : t.account.elybyTitle" size="sm" exclusive @close="emit('close')">
    <div v-if="kind === 'microsoft'" class="flex flex-col gap-3">
      <p v-if="error && !device" class="text-center text-danger">{{ error }}</p>
      <p v-else-if="!device" class="text-center text-muted">{{ t.account.msStarting }}</p>
      <template v-else>
        <div class="fold" :data-folded="codeConfirmed">
          <div>
            <div class="flex flex-col items-center gap-3 pb-1 text-center">
              <p class="text-muted">{{ t.account.msEnterCode }}</p>
              <div class="flex items-center gap-2">
                <span class="selectable font-mono text-3xl font-bold tracking-widest">{{ device.userCode }}</span>
                <button class="btn btn-ghost btn-icon" :aria-label="t.account.copyCode" @click="copyCode">
                  <Check v-if="copied" :size="16" /><Copy v-else :size="16" />
                </button>
              </div>
              <button class="btn" @click="openPage"><ExternalLink :size="15" />{{ t.account.openPage }}</button>
              <p v-if="microsoftLogin.browserError" class="text-danger">{{ microsoftLogin.browserError }}</p>
            </div>
          </div>
        </div>

        <ol class="flex flex-col gap-2" role="list">
          <li v-for="(step, index) in STEPS" :key="step" class="flex items-start gap-2.5" :class="stepState(index) === 'pending' ? 'text-faint' : ''">
            <span class="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center">
              <Check v-if="stepState(index) === 'done'" :size="16" class="step-check text-ok" />
              <X v-else-if="stepState(index) === 'failed'" :size="16" class="step-check text-danger" />
              <span v-else-if="stepState(index) === 'active'" class="step-ring h-3.5 w-3.5" aria-hidden="true"></span>
              <span v-else class="h-1.5 w-1.5 rounded-full bg-current opacity-50" aria-hidden="true"></span>
            </span>
            <div class="min-w-0 flex-1">
              <div class="flex items-baseline justify-between gap-2">
                <span :class="stepState(index) === 'failed' ? 'text-danger' : stepState(index) === 'active' ? 'text-fg' : ''">{{ t.account.msSteps[step] }}</span>
                <span v-if="index === 0 && stepState(0) === 'active'" class="font-mono text-xs text-faint tabular-nums">{{ clock }}</span>
              </div>
              <p v-if="stepState(index) === 'failed'" class="selectable anim-fade mt-0.5 text-sm text-danger">{{ error }}</p>
            </div>
          </li>
        </ol>

        <p v-if="stage === 'done'" class="anim-fade flex items-center justify-center gap-2 font-medium text-ok">
          <Check :size="16" />{{ t.account.msSignedIn(signedInName) }}
        </p>
        <p v-else-if="!error && !codeConfirmed" class="text-center text-faint">{{ t.account.msWaiting }}</p>
      </template>
      <p v-if="microsoftLogin.status === 'cancelling'" class="text-muted">{{ t.account.msCancelling }}</p>
    </div>

    <form v-else class="flex flex-col gap-3" @submit.prevent="signInElyby">
      <input v-model="username" class="input" :placeholder="t.account.elybyLogin" :aria-label="t.account.elybyLogin" autocomplete="username" :disabled="needsTotp || busy" />
      <input v-model="password" class="input" type="password" :placeholder="t.account.elybyPassword" :aria-label="t.account.elybyPassword" autocomplete="current-password" :disabled="needsTotp || busy" />
      <template v-if="needsTotp">
        <p class="text-muted">{{ t.account.elybyTotpHint }}</p>
        <input v-model="totp" class="input" inputmode="numeric" maxlength="8" :placeholder="t.account.elybyTotp" :aria-label="t.account.elybyTotp" autocomplete="one-time-code" :disabled="busy" />
      </template>
      <p v-if="error" class="text-danger">{{ error }}</p>
      <button class="btn btn-primary self-end" type="submit" :disabled="busy || !username.trim() || !password || (needsTotp && !totp.trim())">{{ t.account.signIn }}</button>
      <p v-if="busy" role="status" class="text-muted">{{ cancellingElyby ? t.account.msCancelling : t.account.elybySaving }}</p>
    </form>
    <template #footer>
      <button type="button" class="btn" :disabled="kind === 'elyby' ? cancellingElyby : microsoftLogin.status === 'cancelling' || microsoftLogin.status === 'done'" @click="cancelSignIn">{{ t.account.msCancel }}</button>
      <button v-if="kind === 'microsoft' && (microsoftLogin.status === 'failed' || microsoftLogin.status === 'idle')" class="btn btn-primary" @click="startMicrosoftFlow">{{ t.account.msRetry }}</button>
    </template>
  </ModalDialog>
</template>
