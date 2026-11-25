<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import * as api from '../api/commands'
import type { AiModelInfo, AiProvider, AiSettings } from '../api/types'
import { t } from '../i18n'
import SelectMenu from './SelectMenu.vue'

const presets: Record<AiProvider, string> = {
  ollama: 'http://127.0.0.1:11434/api/chat',
  openAiCompatible: 'https://api.openai.com/v1/chat/completions',
  claude: 'https://api.anthropic.com/v1/messages',
  gemini: 'https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent',
  geminiVertex: 'https://LOCATION-aiplatform.googleapis.com/v1/projects/PROJECT/locations/LOCATION/publishers/google/models/{model}:generateContent',
}
const options = [
  { value: 'ollama', label: 'Ollama' }, { value: 'openAiCompatible', label: 'OpenAI-compatible' },
  { value: 'claude', label: 'Claude' }, { value: 'gemini', label: 'Gemini' }, { value: 'geminiVertex', label: 'Gemini Vertex' },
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
const googleForm = ref(false)
const googlePending = ref(false)
const googleProject = ref('')
const googleLocation = ref('us-central1')
const googleClient = ref('')
const googleSecret = ref('')
let googleRequest = 0
let modelRequest = 0
let rewritingModel = false

const dirty = computed(() => !saved.value || key.value !== '' || draft.value.provider !== saved.value.provider || draft.value.endpoint !== saved.value.endpoint || draft.value.model !== saved.value.model)
function connectionEndpoint(provider: AiProvider, endpoint: string) {
  return provider === 'gemini' || provider === 'geminiVertex'
    ? endpoint.replace(/\/models\/[^/]+:generateContent/, '/models/{model}:generateContent')
    : endpoint
}
const connectionChanged = computed(() => !saved.value || draft.value.provider !== saved.value.provider ||
  connectionEndpoint(draft.value.provider, draft.value.endpoint) !== connectionEndpoint(saved.value.provider, saved.value.endpoint) || !!key.value)
const canList = computed(() => !!saved.value?.endpoint.trim() && (saved.value.provider === 'ollama' || saved.value.hasKey || saved.value.googleConnected))
const canGoogleLogin = computed(() => /^[a-z0-9-]+$/.test(googleProject.value.trim()) && /^[a-z0-9-]+$/.test(googleLocation.value.trim()) &&
  /^[\w-]+\.apps\.googleusercontent\.com$/.test(googleClient.value.trim()))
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
  const provider = value as AiProvider
  const current = saved.value?.provider === provider ? saved.value : null
  draft.value = { provider, model: current?.model ?? '', endpoint: current?.endpoint ?? presets[provider] }
  googleForm.value = false
  googleSecret.value = ''
  status.value = ''
  if (current) void listModels()
}
watch(() => draft.value.model, (model) => {
  if (draft.value.provider !== 'gemini' && draft.value.provider !== 'geminiVertex') return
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
    models.value = result
    modelsLoaded.value = true
    if (result.length === 1 && !draft.value.model && draft.value.provider !== 'geminiVertex') draft.value.model = result[0]!.id
  } catch (e) {
    if (request === modelRequest && !connectionChanged.value) modelError.value = String(e)
  } finally {
    if (request === modelRequest) modelLoading.value = false
  }
}
async function load() {
  busy.value = true
  try {
    saved.value = await api.getAiSettings()
    draft.value = { provider: saved.value.provider, endpoint: saved.value.endpoint, model: saved.value.model }
    void listModels()
  } catch (e) { error.value = String(e) } finally { busy.value = false }
}
async function save(clear = false) {
  busy.value = true; error.value = ''; status.value = ''
  const refresh = connectionChanged.value || clear
  if (refresh) invalidateModels()
  try {
    saved.value = await api.saveAiSettings({ ...draft.value }, clear ? '' : key.value || null)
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
function toggleGoogleForm() {
  googleForm.value = !googleForm.value
  if (!googleForm.value) {
    googleSecret.value = ''
    return
  }
  const target = /\/v1\/projects\/([a-z0-9-]+)\/locations\/([a-z0-9-]+)\/publishers\/google\/models\//.exec(draft.value.endpoint)
  if (target) {
    googleProject.value = target[1]!
    googleLocation.value = target[2]!
  }
}
async function loginGoogle() {
  if (busy.value || !canGoogleLogin.value || draft.value.provider !== 'geminiVertex') return
  const request = ++googleRequest
  busy.value = true; googlePending.value = true; error.value = ''; status.value = ''
  const project = googleProject.value.trim()
  const location = googleLocation.value.trim()
  const host = location === 'global' ? 'aiplatform.googleapis.com' : `${location}-aiplatform.googleapis.com`
  const model = encodeURIComponent(draft.value.model.trim()) || '{model}'
  const endpoint = `https://${host}/v1/projects/${project}/locations/${location}/publishers/google/models/${model}:generateContent`
  try {
    const profile = await api.saveAiSettings({ ...draft.value, endpoint }, null)
    saved.value = profile
    draft.value = { provider: profile.provider, model: profile.model, endpoint: profile.endpoint }
    if (request !== googleRequest) return
    const connected = await api.aiGoogleLogin(googleClient.value.trim(), googleSecret.value.trim() || null)
    if (request !== googleRequest) return
    saved.value = connected
    googleForm.value = false
    invalidateModels()
    void listModels()
  } catch (cause) {
    if (request === googleRequest) error.value = String(cause)
  } finally {
    if (request === googleRequest) {
      googlePending.value = false; busy.value = false; googleSecret.value = ''
    }
  }
}
async function cancelGoogle() {
  ++googleRequest
  googlePending.value = false
  try { await api.cancelAiGoogleLogin() }
  catch (cause) { error.value = String(cause) }
  finally { busy.value = false; googleSecret.value = '' }
}
async function disconnectGoogle() {
  busy.value = true; error.value = ''; status.value = ''
  try {
    saved.value = await api.disconnectAiGoogle()
    invalidateModels()
    void listModels()
  } catch (cause) { error.value = String(cause) }
  finally { busy.value = false }
}
onMounted(load)
onBeforeUnmount(() => {
  invalidateModels()
  if (googlePending.value) void cancelGoogle()
})
</script>

<template>
  <section class="card flex min-w-0 flex-col gap-3 p-4">
    <label class="flex flex-col gap-1"><span class="font-medium">{{ t.ai.provider }}</span><SelectMenu :model-value="draft.provider" :options="options" :aria-label="t.ai.provider" :disabled="busy" @update:model-value="selectProvider" /></label>
    <label class="flex flex-col gap-1"><span class="font-medium">{{ t.ai.endpoint }}</span><input v-model="draft.endpoint" class="input" autocomplete="off" :disabled="busy" /></label>
    <div v-if="draft.provider === 'geminiVertex'" class="flex min-w-0 flex-col gap-2 rounded-md border border-line bg-surface p-3">
      <div class="flex flex-wrap items-center gap-2">
        <span class="min-w-0 flex-1 font-medium">{{ t.aiGoogle.title }}</span>
        <template v-if="saved?.googleConnected && !connectionChanged && !googlePending">
          <span class="text-[12px] text-muted" role="status">{{ t.aiGoogle.connected }}</span>
          <button type="button" class="btn" :disabled="busy" @click="disconnectGoogle">{{ t.aiGoogle.disconnect }}</button>
        </template>
        <button v-else-if="!googleForm" type="button" class="btn" :disabled="busy" @click="toggleGoogleForm">{{ t.aiGoogle.signIn }}</button>
      </div>
      <p v-if="googleForm" class="text-[12px] text-muted">{{ t.aiGoogle.hint }}</p>
      <div v-if="googleForm" class="grid gap-2 sm:grid-cols-2">
        <label class="flex min-w-0 flex-col gap-1"><span>{{ t.aiGoogle.project }}</span><input v-model="googleProject" class="input min-w-0" autocomplete="off" maxlength="128" :disabled="busy" /></label>
        <label class="flex min-w-0 flex-col gap-1"><span>{{ t.aiGoogle.location }}</span><input v-model="googleLocation" class="input min-w-0" autocomplete="off" maxlength="40" :disabled="busy" /></label>
        <label class="flex min-w-0 flex-col gap-1"><span>{{ t.aiGoogle.client }}</span><input v-model="googleClient" class="input min-w-0" autocomplete="off" maxlength="256" :disabled="busy" /></label>
        <label class="flex min-w-0 flex-col gap-1"><span>{{ t.aiGoogle.secret }}</span><input v-model="googleSecret" type="password" class="input min-w-0" autocomplete="new-password" maxlength="1024" :disabled="busy" /></label>
      </div>
      <div v-if="googleForm" class="flex flex-wrap items-center gap-2">
        <button v-if="!googlePending" type="button" class="btn btn-primary" :disabled="busy || !canGoogleLogin" @click="loginGoogle">{{ t.aiGoogle.openBrowser }}</button>
        <button type="button" class="btn" @click="googlePending ? cancelGoogle() : toggleGoogleForm()">{{ t.common.cancel }}</button>
        <span v-if="googlePending" class="text-[12px] text-muted" role="status">{{ t.aiGoogle.waiting }}</span>
      </div>
    </div>
    <label class="flex flex-col gap-1"><span class="font-medium">{{ t.ai.key }}</span><input v-model="key" type="password" class="input" autocomplete="new-password" :disabled="busy" /></label>
    <p class="text-[12px] text-faint">{{ t.ai.keyHint }}</p>
    <p v-if="saved?.hasKey && !connectionChanged" class="text-[12px] text-muted">{{ t.ai.savedKey }}</p>
    <div class="flex flex-col gap-1">
      <span class="font-medium">{{ t.ai.model }}</span>
      <div class="flex min-w-0 gap-2">
        <SelectMenu v-model="draft.model" class="min-w-0 flex-1" searchable :options="modelOptions" :placeholder="t.ai.selectModel" :aria-label="t.ai.model" :disabled="busy || connectionChanged || !models.length" />
        <button type="button" class="btn shrink-0" :disabled="busy || modelLoading || !canList || connectionChanged" @click="listModels">{{ t.ai.refreshModels }}</button>
      </div>
      <p v-if="modelLoading" role="status" class="text-[12px] text-muted">{{ t.ai.loadingModels }}</p>
      <p v-else-if="modelError" role="alert" class="break-words text-[12px] text-danger">{{ t.ai.modelsFailed }}: {{ modelError }}</p>
      <p v-else-if="connectionChanged" class="text-[12px] text-muted">{{ t.ai.saveConnection }}</p>
      <p v-else-if="!canList" class="text-[12px] text-muted">{{ t.ai.connectForModels }}</p>
      <p v-else-if="modelsLoaded && !models.length" class="text-[12px] text-muted">{{ t.ai.noModels }}</p>
      <p v-if="models.length && draft.provider !== 'ollama'" class="text-[12px] text-faint">{{ draft.provider === 'geminiVertex' ? t.aiGoogle.catalogHint : t.ai.modelsHint }}</p>
      <label class="flex flex-col gap-1"><span class="text-[12px] text-muted">{{ t.ai.manualModel }}</span><input v-model="draft.model" class="input" autocomplete="off" :disabled="busy" /></label>
    </div>
    <div class="flex flex-wrap gap-2">
      <button class="btn btn-primary" :disabled="busy || !saved" @click="save()">{{ t.ai.save }}</button>
      <button class="btn" :disabled="busy || dirty || !saved?.configured" :title="dirty ? t.ai.unsaved : ''" @click="test">{{ t.ai.test }}</button>
      <button v-if="saved?.hasKey" class="btn btn-ghost" :disabled="busy || dirty" @click="save(true)">{{ t.ai.clearKey }}</button>
    </div>
    <p v-if="status" role="status" class="text-[12px] text-muted">{{ status }}</p>
    <p v-if="error" role="alert" class="break-words text-[12px] text-danger">{{ t.ai.error }}: {{ error }}</p>
  </section>
</template>
