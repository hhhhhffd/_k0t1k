<script lang="ts">
// Keep writes alive across settings-section unmounts and wait for them before reloading.
let pendingSave: Promise<void> = Promise.resolve()
let pendingSaveError = ''
</script>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import * as api from '../api/commands'
import type { AiModelInfo, AiProvider, AiSettings } from '../api/types'
import { t } from '../i18n'
import { openExternal } from '../utils/external'
import SelectMenu from './SelectMenu.vue'

const presets: Record<AiProvider, string> = {
  ollama: 'http://127.0.0.1:11434/api/chat',
  openAiCompatible: 'https://api.openai.com/v1/chat/completions',
  claude: 'https://api.anthropic.com/v1/messages',
  gemini: 'https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent',
}
const options = [
  { value: 'ollama', label: 'Ollama' }, { value: 'openAiCompatible', label: 'OpenAI' },
  { value: 'claude', label: 'Claude' }, { value: 'gemini', label: 'Gemini' },
]
const saved = ref<AiSettings | null>(null)
const draft = ref({ provider: 'ollama' as AiProvider, endpoint: presets.ollama, model: '' })
const key = ref('')
const busy = ref(false)
const status = ref('')
const error = ref('')
const models = ref<AiModelInfo[]>([])
const modelLoading = ref(false)
const modelError = ref('')
const modelsLoaded = ref(false)
const ollamaConnected = ref(false)
const accountBusy = ref(false)
const authError = ref('')
let authRequest = 0
let modelRequest = 0
let rewritingModel = false

const dirty = computed(() => !saved.value || key.value !== '' || draft.value.provider !== saved.value.provider || draft.value.endpoint !== saved.value.endpoint || draft.value.model !== saved.value.model)
function connectionEndpoint(provider: AiProvider, endpoint: string) {
  return provider === 'gemini'
    ? endpoint.replace(/\/models\/[^/]+:generateContent$/, '/models/{model}:generateContent')
    : endpoint
}
const connectionChanged = computed(() => !saved.value || draft.value.provider !== saved.value.provider ||
  connectionEndpoint(draft.value.provider, draft.value.endpoint) !== connectionEndpoint(saved.value.provider, saved.value.endpoint) || !!key.value)
const canList = computed(() => !!saved.value?.endpoint.trim() && (saved.value.provider === 'ollama' || saved.value.hasKey || saved.value.openaiConnected))
const builtinOpenai = computed(() => draft.value.provider === 'openAiCompatible' &&
  [presets.openAiCompatible, 'https://api.openai.com/v1/responses'].includes(draft.value.endpoint))
const localOllama = computed(() => {
  if (draft.value.provider !== 'ollama') return false
  try {
    const url = new URL(draft.value.endpoint)
    return (url.hostname === 'localhost' || url.hostname === '[::1]' || /^127(?:\.\d+){3}$/.test(url.hostname)) && url.pathname === '/api/chat'
  } catch { return false }
})
const modelOptions = computed(() => {
  const result = models.value.map((model) => ({ value: model.id, label: model.displayName && model.displayName !== model.id ? `${model.displayName} (${model.id})` : model.id }))
  if (draft.value.model && !result.some((option) => option.value === draft.value.model)) {
    result.unshift({ value: draft.value.model, label: draft.value.model })
  }
  return result
})
function invalidateModels() {
  modelRequest++
  models.value = []
  modelLoading.value = false
  modelsLoaded.value = false
  modelError.value = ''
}
// An unsaved credential is only for the destination the user entered it for.
watch(() => draft.value.endpoint, () => {
  if (rewritingModel) return
  key.value = ''
  invalidateModels()
}, { flush: 'sync' })
function selectProvider(value: string) {
  if (!(value in presets) || value === draft.value.provider) return
  key.value = ''
  invalidateModels()
  ollamaConnected.value = false
  authError.value = ''
  const provider = value as AiProvider
  const current = saved.value?.provider === provider ? saved.value : null
  draft.value = { provider, model: current?.model ?? '', endpoint: current?.endpoint ?? presets[provider] }
  status.value = ''
  void save()
}
watch(() => draft.value.model, (model) => {
  if (draft.value.provider !== 'gemini') return
  rewritingModel = true
  draft.value.endpoint = draft.value.endpoint.replace(/\/models\/[^/]+:generateContent$/, `/models/${encodeURIComponent(model.trim()) || '{model}'}:generateContent`)
  rewritingModel = false
})
async function listModels() {
  if (!canList.value || connectionChanged.value) return
  const request = ++modelRequest
  modelLoading.value = true; modelError.value = ''; modelsLoaded.value = false
  try {
    const result = await api.listAiModels()
    if (request !== modelRequest || connectionChanged.value) return
    if (localOllama.value) {
      try {
        const connected = await api.aiOllamaCloudStatus()
        if (request !== modelRequest || connectionChanged.value) return
        ollamaConnected.value = connected
        authError.value = ''
        if (connected) {
          const cloud = await api.listAiOllamaCloudModels()
          const present = new Set(result.map((model) => model.id))
          result.push(...cloud.filter((model) => !present.has(model.id)))
        }
      } catch (cause) {
        if (request === modelRequest && !connectionChanged.value) authError.value = String(cause)
      }
    }
    if (request !== modelRequest || connectionChanged.value) return
    models.value = result
    modelsLoaded.value = true
    if (result.length === 1 && !draft.value.model && !dirty.value && !accountBusy.value) selectModel(result[0]!.id)
  } catch (e) {
    if (request === modelRequest && !connectionChanged.value) modelError.value = String(e)
  } finally {
    if (request === modelRequest) modelLoading.value = false
  }
}
async function load() {
  busy.value = true
  try {
    await pendingSave
    error.value = pendingSaveError
    saved.value = await api.getAiSettings()
    draft.value = { provider: saved.value.provider, endpoint: saved.value.endpoint, model: saved.value.model }
    void listModels()
  } catch (e) { error.value = String(e) } finally { busy.value = false }
}
async function save(clear = false) {
  busy.value = true; error.value = ''; status.value = ''
  const refresh = connectionChanged.value || clear
  if (refresh) invalidateModels()
  const settings = { ...draft.value }
  const credential = clear ? '' : key.value || null
  const operation = api.saveAiSettings(settings, credential)
  pendingSaveError = ''
  pendingSave = operation.then(() => {}, (cause) => { pendingSaveError = String(cause) })
  try {
    saved.value = await operation
    draft.value = { provider: saved.value.provider, endpoint: saved.value.endpoint, model: saved.value.model }
    key.value = ''
    status.value = t.ai.saved
    if (refresh || (!modelsLoaded.value && !modelLoading.value)) void listModels()
  } catch (e) { error.value = String(e) } finally { busy.value = false }
}
async function test() {
  busy.value = true; error.value = ''; status.value = ''
  try { await api.aiTestConnection(); status.value = t.ai.tested }
  catch (e) { error.value = String(e) } finally { busy.value = false }
}
function selectModel(id: string) {
  if (!id || busy.value || accountBusy.value || draft.value.model === id) return
  draft.value.model = id
  void save()
}
function applyConnectedProfile(profile: AiSettings) {
  saved.value = profile
  draft.value = { provider: profile.provider, endpoint: profile.endpoint, model: profile.model }
  invalidateModels()
}
async function signInOpenai() {
  const request = ++authRequest
  invalidateModels()
  accountBusy.value = true; authError.value = ''; status.value = ''
  try {
    const profile = await api.aiOpenaiLogin()
    if (request !== authRequest) return
    applyConnectedProfile(profile)
    accountBusy.value = false
    void listModels()
  } catch (cause) {
    if (request === authRequest) authError.value = String(cause)
  } finally {
    if (request === authRequest) accountBusy.value = false
  }
}
async function cancelOpenai() {
  ++authRequest
  try { await api.cancelAiOpenaiLogin() }
  catch (cause) { authError.value = String(cause) }
  finally { accountBusy.value = false }
}
async function disconnectOpenai() {
  busy.value = true; authError.value = ''; status.value = ''
  try { applyConnectedProfile(await api.disconnectAiOpenai()) }
  catch (cause) { authError.value = String(cause) }
  finally { busy.value = false }
}
async function signInOllama() {
  accountBusy.value = true; authError.value = ''; status.value = ''
  try {
    await api.aiOllamaCloudLogin()
    ollamaConnected.value = true
    void listModels()
  } catch (cause) { authError.value = String(cause) }
  finally { accountBusy.value = false }
}
onMounted(load)
onBeforeUnmount(() => {
  invalidateModels()
  if (accountBusy.value && builtinOpenai.value) void cancelOpenai()
})
</script>

<template>
  <section class="card flex min-w-0 flex-col gap-3 p-4">
    <label class="flex flex-col gap-1"><span class="font-medium">{{ t.ai.provider }}</span><SelectMenu :model-value="draft.provider" :options="options" :aria-label="t.ai.provider" :disabled="busy || accountBusy" @update:model-value="selectProvider" /></label>
    <div v-if="builtinOpenai || localOllama || draft.provider === 'gemini'" class="flex flex-col gap-2 rounded-md border border-line bg-surface p-3">
      <div class="flex flex-wrap items-center gap-2">
        <span class="min-w-0 flex-1 font-medium">{{ builtinOpenai ? 'ChatGPT' : localOllama ? 'Ollama Cloud' : 'Google AI Studio' }}</span>
        <template v-if="builtinOpenai">
          <button v-if="accountBusy" type="button" class="btn" @click="cancelOpenai">{{ t.common.cancel }}</button>
          <button v-else-if="saved?.openaiConnected && !connectionChanged" type="button" class="btn" :disabled="busy" @click="disconnectOpenai">{{ t.aiAccount.disconnect }}</button>
          <button v-else type="button" class="btn btn-primary" :disabled="busy || connectionChanged" @click="signInOpenai">{{ t.aiAccount.openaiSignIn }}</button>
        </template>
        <button v-else-if="localOllama && (!ollamaConnected || connectionChanged)" type="button" class="btn btn-primary" :disabled="busy || accountBusy || connectionChanged" @click="signInOllama">{{ t.aiAccount.ollamaSignIn }}</button>
        <button v-else-if="draft.provider === 'gemini'" type="button" class="btn" @click="openExternal('https://aistudio.google.com/apikey')">{{ t.aiAccount.openStudio }}</button>
      </div>
      <p v-if="accountBusy" class="text-[12px] text-muted" role="status">{{ t.aiAccount.waiting }}</p>
      <p v-else-if="!connectionChanged && (builtinOpenai && saved?.openaiConnected || localOllama && ollamaConnected)" class="text-[12px] text-muted" role="status">{{ t.aiAccount.connected }}</p>
      <p v-else-if="localOllama" class="text-[12px] text-muted">{{ t.aiAccount.ollamaHint }} <button type="button" class="text-accent underline" @click="openExternal('https://ollama.com/download')">{{ t.aiAccount.getOllama }}</button></p>
      <p v-else-if="draft.provider === 'gemini'" class="text-[12px] text-muted">{{ t.aiAccount.geminiHint }}</p>
      <p v-if="authError" class="break-words text-[12px] text-danger" role="alert">{{ t.ai.error }}: {{ authError }}</p>
    </div>
    <details>
      <summary class="cursor-pointer font-medium">{{ t.ai.credentials }}</summary>
      <label class="mt-2 flex flex-col gap-1"><span>{{ t.ai.key }}</span><input v-model="key" type="password" class="input" autocomplete="new-password" :disabled="busy" /></label>
      <p class="text-[12px] text-faint">{{ t.ai.keyHint }}</p>
      <p v-if="saved?.hasKey && !connectionChanged" class="text-[12px] text-muted">{{ t.ai.savedKey }}</p>
    </details>
    <div class="flex flex-col gap-1">
      <span class="font-medium">{{ t.ai.model }}</span>
      <div class="flex min-w-0 gap-2">
        <SelectMenu :model-value="draft.model" class="min-w-0 flex-1" searchable :options="modelOptions" :placeholder="t.ai.selectModel" :aria-label="t.ai.model" :disabled="busy || accountBusy || connectionChanged || !models.length" @update:model-value="selectModel" />
        <button type="button" class="btn shrink-0" :disabled="busy || modelLoading || !canList || connectionChanged" @click="listModels">{{ t.ai.refreshModels }}</button>
      </div>
      <p v-if="modelLoading" role="status" class="text-[12px] text-muted">{{ t.ai.loadingModels }}</p>
      <p v-else-if="modelError" role="alert" class="break-words text-[12px] text-danger">{{ t.ai.modelsFailed }}: {{ modelError }}</p>
      <p v-else-if="connectionChanged" class="text-[12px] text-muted">{{ t.ai.saveConnection }}</p>
      <p v-else-if="!canList" class="text-[12px] text-muted">{{ t.ai.connectForModels }}</p>
      <p v-else-if="modelsLoaded && !models.length" class="text-[12px] text-muted">{{ t.ai.noModels }}</p>
      <p v-if="models.length && draft.provider !== 'ollama'" class="text-[12px] text-faint">{{ t.ai.modelsHint }}</p>
      <details>
        <summary class="cursor-pointer text-[12px] text-muted">{{ t.ai.manualModel }}</summary>
        <label class="mt-1 flex flex-col gap-1"><span class="sr-only">{{ t.ai.manualModel }}</span><input v-model="draft.model" class="input" autocomplete="off" :disabled="busy" /></label>
      </details>
    </div>
    <details>
      <summary class="cursor-pointer font-medium">{{ t.ai.advanced }}</summary>
      <label class="mt-2 flex flex-col gap-1"><span>{{ t.ai.endpoint }}</span><input v-model="draft.endpoint" class="input" autocomplete="off" :disabled="busy || accountBusy" /></label>
      <button v-if="builtinOpenai && !saved?.openaiConnected && !connectionChanged" type="button" class="btn mt-2" :disabled="busy || accountBusy" @click="disconnectOpenai">{{ t.aiAccount.forgetOpenai }}</button>
    </details>
    <div class="flex flex-wrap gap-2">
      <button class="btn btn-primary" :disabled="busy || accountBusy || !saved" @click="save()">{{ t.ai.save }}</button>
      <button class="btn" :disabled="busy || accountBusy || dirty || !saved?.configured" :title="dirty ? t.ai.unsaved : ''" @click="test">{{ t.ai.test }}</button>
      <button v-if="saved?.hasKey" class="btn btn-ghost" :disabled="busy || dirty" @click="save(true)">{{ t.ai.clearKey }}</button>
    </div>
    <p v-if="status" role="status" class="text-[12px] text-muted">{{ status }}</p>
    <p v-if="error" role="alert" class="break-words text-[12px] text-danger">{{ t.ai.error }}: {{ error }}</p>
  </section>
</template>
