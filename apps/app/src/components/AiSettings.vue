<script lang="ts">
// A browser sign-in or disk write may finish after the user leaves this settings page.
let pendingWrite: Promise<void> = Promise.resolve()
let pendingLogin: Promise<AiSettings> | undefined
</script>

<script setup lang="ts">
import { Check, CircleUserRound, KeyRound, Monitor, RefreshCw } from '@lucide/vue'
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import * as api from '../api/commands'
import type { AiModelInfo, AiProvider, AiSettings } from '../api/types'
import { t } from '../i18n'
import { errorMessage } from '../utils/format'
import { openExternal } from '../utils/external'
import SelectMenu from './SelectMenu.vue'
import ConfirmDialog from './ConfirmDialog.vue'

const emit = defineEmits<{ configured: [] }>()

const responses = 'https://api.openai.com/v1/responses'
const presets: Record<AiProvider, string> = {
  ollama: 'http://127.0.0.1:11434/api/chat', openAiCompatible: 'https://api.openai.com/v1/chat/completions',
  claude: 'https://api.anthropic.com/v1/messages', gemini: 'https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent',
  groq: 'https://api.groq.com/openai/v1/chat/completions',
}
const services = [{ value: 'openAiCompatible', label: 'OpenAI / OpenAI-compatible' }, { value: 'claude', label: 'Claude' }, { value: 'gemini', label: 'Gemini' }, { value: 'groq', label: 'Groq' }]
const methods = computed(() => [
  { id: 'chatgpt', title: 'ChatGPT', detail: t.aiSetup.plan, icon: CircleUserRound },
  { id: 'ollama', title: 'Ollama', detail: t.aiSetup.local, icon: Monitor },
  { id: 'api', title: t.aiSetup.api, detail: 'OpenAI · Claude · Gemini · Groq', icon: KeyRound },
] as const)
const saved = ref<AiSettings>()
const draft = ref({ provider: 'ollama' as AiProvider, endpoint: presets.ollama, model: '' })
const method = computed(() => draft.value.provider === 'ollama' ? 'ollama' : draft.value.provider === 'openAiCompatible' && draft.value.endpoint === responses ? 'chatgpt' : 'api')
const key = ref('')
const busy = ref('loading')
const waiting = ref(false)
const error = ref('')
const status = ref('')
const models = ref<AiModelInfo[]>([])
const listing = ref(false)
const modelError = ref('')
const cloud = ref(false)
const confirmExit = ref(false)
const manual = ref(false)
let alive = true
let listRevision = 0
const changedConnection = computed(() => !!key.value || saved.value?.provider !== draft.value.provider || saved.value?.endpoint !== draft.value.endpoint)
const dirty = computed(() => changedConnection.value || draft.value.model !== saved.value?.model)
const locked = computed(() => !!busy.value || waiting.value)
const savedKeyHint = computed(() => saved.value?.hasKey && !changedConnection.value ? saved.value.keyHint ?? '' : '')
const canList = computed(() => !!saved.value && !changedConnection.value && (method.value === 'chatgpt' ? saved.value.openaiConnected : method.value === 'ollama' || saved.value.hasKey))
const localOllama = computed(() => {
  if (method.value !== 'ollama') return false
  try { const u = new URL(draft.value.endpoint); return u.pathname === '/api/chat' && (u.hostname === 'localhost' || u.hostname === '[::1]' || /^127(?:\.\d+){3}$/.test(u.hostname)) } catch { return false }
})
const options = computed(() => {
  const items = models.value.map(m => ({ value: m.id, label: m.displayName || m.id }))
  if (draft.value.model && !items.some(m => m.value === draft.value.model)) items.unshift({ value: draft.value.model, label: draft.value.model })
  return items
})
function resetList() { ++listRevision; listing.value = false; models.value = []; modelError.value = ''; cloud.value = false; manual.value = false }
function apply(s: AiSettings) { saved.value = s; draft.value = {provider:s.provider, endpoint:s.endpoint, model:s.model}; key.value = '' }
function report(e: unknown) { error.value = errorMessage(e) }
async function visit(url: string) { try { await openExternal(url) } catch(e) { report(e) } }
async function list() {
  if (!canList.value || !alive) return
  const id = ++listRevision; listing.value = true; modelError.value = ''
  const current = () => alive && id === listRevision && !changedConnection.value
  try {
    const found = await api.listAiModels()
    if (!current()) return
    models.value = found
    if (localOllama.value) {
      try {
        const connected = await api.aiOllamaCloudStatus(); if (!current()) return
        cloud.value = connected
        if (connected) { const extra = await api.listAiOllamaCloudModels(); if (!current()) return; const ids = new Set(found.map(m => m.id)); models.value = [...found, ...extra.filter(m => !ids.has(m.id))] }
      } catch(e) { if (current()) modelError.value = errorMessage(e) }
    }
    if (current() && models.value.length === 1 && !draft.value.model && !dirty.value && !locked.value) await selectModel(models.value[0]!.id)
  } catch(e) {
    if (current()) {
      models.value = []; modelError.value = errorMessage(e)
      if (method.value === 'chatgpt') {
        try { const latest = await api.getAiSettings(); if (current()) saved.value = latest }
        catch (readError) { if (current()) report(readError) }
      }
    }
  } finally { if (id === listRevision) listing.value = false }
}
async function save(clear = false) {
  const refresh = changedConnection.value || clear
  if (refresh) resetList()
  busy.value = 'saving'; status.value = ''; error.value = ''
  const op = api.saveAiSettings({...draft.value}, clear ? '' : key.value || null)
  pendingWrite = op.then(() => {}, () => {}) // The caller displays failures; subsequent loads wait for the write.
  try { const s = await op; if (!alive) return; apply(s); status.value = t.ai.saved; if (s.configured) emit('configured') }
  catch(e) { report(e); return }
  finally { busy.value = '' }
  if (refresh) void list()
}
function switchTo(provider: AiProvider, endpoint = presets[provider]) {
  if (locked.value || (draft.value.provider === provider && draft.value.endpoint === endpoint)) return
  resetList(); key.value = ''; draft.value = {provider, endpoint, model:''}; void save()
}
function selectMethod(id: 'chatgpt' | 'ollama' | 'api') { if (id !== method.value) switchTo(id === 'ollama' ? 'ollama' : 'openAiCompatible', id === 'chatgpt' ? responses : undefined) }
async function selectModel(id: string) { if (!id || locked.value || id === draft.value.model) return; draft.value.model = id; await save() }
async function finishLogin(op: Promise<AiSettings>) {
  waiting.value = true; error.value = ''; status.value = ''; resetList()
  try { const profile = await op; if (alive) { apply(profile); status.value = t.aiAccount.connected } }
  catch(e) { if (alive) report(e) }
  finally { if (pendingLogin === op) pendingLogin = undefined; waiting.value = false }
  if (alive && saved.value?.openaiConnected) void list()
}
function login() { if (!locked.value) void finishLogin(pendingLogin ??= api.aiOpenaiLogin()) }
async function cancel() { try { await api.cancelAiOpenaiLogin() } catch(e) { report(e) } }
async function disconnect() {
  confirmExit.value = false; busy.value = 'exit'; error.value = ''; status.value = ''; resetList()
  try { apply(await api.disconnectAiOpenai()) } catch(e) { report(e); try { apply(await api.getAiSettings()) } catch(readError) { error.value += ` · ${errorMessage(readError)}` } } finally { busy.value = '' }
}
async function connectCloud() {
  busy.value = 'cloud'; error.value = ''; status.value = ''
  try { await api.aiOllamaCloudLogin(); cloud.value = true } catch(e) { report(e) } finally { busy.value = '' }
  if (cloud.value) void list()
}
async function test() {
  busy.value = 'test'; status.value = ''; error.value = ''
  try { await api.aiTestConnection(); status.value = t.ai.tested } catch(e) { report(e) } finally { busy.value = '' }
}
async function load() {
  busy.value = 'loading'; error.value = ''
  try { await pendingWrite; const s = await api.getAiSettings(); if (!alive) return; apply(s) } catch(e) { report(e); return } finally { busy.value = '' }
  if (pendingLogin) void finishLogin(pendingLogin); else void list()
}
onMounted(load)
onBeforeUnmount(() => { alive = false; ++listRevision })
</script>

<template>
  <section class="ai-connect card flex min-w-0 flex-col gap-4 p-4" :aria-label="t.aiSetup.connection">
    <h3 class="font-semibold">{{ t.aiSetup.connection }}</h3>
    <div class="method-list" role="group" :aria-label="t.ai.provider">
      <button v-for="m in methods" :key="m.id" type="button" class="method" :aria-pressed="method === m.id" :disabled="locked || !saved" @click="selectMethod(m.id)">
        <component :is="m.icon" :size="19" aria-hidden="true" /><span class="min-w-0"><strong>{{ m.title }}</strong><small>{{ m.detail }}</small></span>
        <Check v-if="method === m.id" :size="14" class="ml-auto shrink-0 text-accent" aria-hidden="true" />
      </button>
    </div>
    <p v-if="busy === 'loading'" role="status" class="text-muted">{{ t.common.loading }}</p>
    <template v-else-if="saved">
      <div v-if="method === 'chatgpt'" class="account-row">
        <div class="min-w-0"><strong>{{ saved.openaiConnected ? t.aiSetup.usingPlan : t.aiSetup.continueTitle }}</strong><p>{{ saved.openaiConnected ? t.aiSetup.remembered : t.aiSetup.planHint }}</p><button v-if="saved.openaiConnected" class="text-accent underline" @click="visit('https://chatgpt.com/settings/usage')">{{ t.aiSetup.usage }}</button></div>
        <button v-if="waiting" class="btn" @click="cancel">{{ t.account.msCancel }}</button>
        <button v-else-if="saved.openaiConnected" class="btn btn-ghost" :disabled="locked" @click="confirmExit = true">{{ t.aiAccount.disconnect }}</button>
        <button v-else class="btn btn-primary" :disabled="locked || changedConnection" @click="login">{{ t.aiAccount.openaiSignIn }}</button>
      </div>
      <template v-else>
        <label v-if="method === 'api'" class="field"><span>{{ t.ai.provider }}</span><SelectMenu :model-value="draft.provider" :options="services" :disabled="locked" :aria-label="t.ai.provider" @update:model-value="switchTo($event as AiProvider)" /></label>
        <p v-if="localOllama" class="text-muted">{{ t.aiSetup.localHint }} <button class="text-accent underline" @click="visit('https://ollama.com/download')">{{ t.aiAccount.getOllama }}</button></p>
        <label v-if="method === 'api' || !localOllama" class="field"><span>{{ t.ai.key }}</span><input v-model="key" type="password" class="input" autocomplete="new-password" :disabled="locked" :placeholder="savedKeyHint" /><small v-if="savedKeyHint" class="text-muted">{{ t.ai.savedKey }}: {{ savedKeyHint }}</small></label>
        <button v-if="draft.provider === 'gemini'" class="self-start text-accent underline" @click="visit('https://aistudio.google.com/apikey')">{{ t.aiAccount.openStudio }}</button>
        <button v-if="draft.provider === 'groq'" class="self-start text-accent underline" @click="visit('https://console.groq.com/keys')">{{ t.aiAccount.openGroqKeys }}</button>
        <details><summary>{{ t.ai.advanced }}</summary><label class="field mt-2"><span>{{ t.ai.endpoint }}</span><input v-model="draft.endpoint" class="input" :disabled="locked" autocomplete="off" spellcheck="false" @input="key = ''; resetList()" /></label>
          <button v-if="saved.hasKey && !changedConnection" class="btn btn-ghost mt-2" :disabled="locked" @click="save(true)">{{ t.ai.clearKey }}</button>
        </details>
        <details v-if="localOllama"><summary>Ollama Cloud</summary><p class="my-2 text-muted">{{ cloud ? t.aiAccount.connected : t.aiAccount.ollamaHint }}</p><button v-if="!cloud" class="btn" :disabled="locked || changedConnection" @click="connectCloud">{{ t.aiAccount.ollamaSignIn }}</button></details>
      </template>
      <p v-if="waiting || busy === 'cloud'" role="status" class="text-muted">{{ t.aiAccount.waiting }}</p>
      <button v-if="changedConnection" class="btn btn-primary self-start" :disabled="locked" @click="save()">{{ t.ai.save }}</button>
      <div v-if="canList" class="flex min-w-0 flex-col gap-2 border-t border-line pt-3">
        <div class="flex items-center justify-between gap-2"><h3 class="font-semibold">{{ t.ai.model }}</h3><button class="btn btn-ghost" :disabled="locked || listing" @click="list"><RefreshCw :size="14" :class="listing && 'motion-safe:animate-spin'" />{{ t.ai.refreshModels }}</button></div>
        <SelectMenu v-if="options.length" :model-value="draft.model" :options="options" :aria-label="t.ai.model" :placeholder="t.ai.selectModel" :disabled="locked || listing" searchable @update:model-value="selectModel" />
        <p v-if="listing" class="text-muted" role="status">{{ t.ai.loadingModels }}</p>
        <p v-else-if="modelError" role="alert" class="break-words text-danger">{{ t.ai.modelsFailed }}: {{ modelError }}</p>
        <p v-else-if="!options.length" class="text-muted">{{ t.ai.noModels }}</p>
        <button v-if="!manual" class="self-start text-[12px] text-muted underline" @click="manual = true">{{ t.ai.manualModel }}</button>
        <label v-else class="field"><span>{{ t.ai.manualModel }}</span><input v-model="draft.model" class="input" :disabled="locked" autocomplete="off" /></label>
        <div class="flex flex-wrap gap-2"><button v-if="dirty" class="btn btn-primary" :disabled="locked" @click="save()">{{ t.ai.save }}</button><button v-else-if="saved.configured" class="btn" :disabled="locked" @click="test">{{ busy === 'test' ? t.common.loading : t.ai.test }}</button></div>
      </div>
      <p v-else-if="modelError" role="alert" class="text-danger">{{ modelError }}</p>
    </template>
    <p v-if="status" role="status" class="text-muted">{{ status }}</p>
    <p v-if="error" role="alert" class="break-words text-danger">{{ error }} <button v-if="!saved" class="underline" @click="load">{{ t.ai.retry }}</button></p>
    <button v-if="error && method === 'chatgpt' && saved && !saved.openaiConnected && !locked" class="self-start text-muted underline" @click="confirmExit = true">{{ t.aiAccount.forgetOpenai }}</button>
    <ConfirmDialog v-if="confirmExit" :title="t.aiSetup.signOut" :text="t.aiSetup.signOutHint" :confirm-label="t.aiAccount.disconnect" @confirm="disconnect" @close="confirmExit = false" />
  </section>
</template>

<style scoped>
.ai-connect { max-width: 50rem; }
.method-list { display:grid; grid-template-columns:repeat(auto-fit,minmax(min(100%,10rem),1fr)); gap:.5rem; }
.method { display:flex; align-items:center; gap:.65rem; min-height:3.75rem; padding:.65rem .75rem; text-align:left; border:1px solid var(--c-line); border-radius:.5rem; }
.method[aria-pressed=true] { border-color:var(--c-accent); background:color-mix(in srgb,var(--c-accent) 8%,transparent); }
.method small,.account-row p { display:block; color:var(--c-muted); font-size:.8rem; }
.account-row { display:flex; align-items:center; justify-content:space-between; gap:.75rem; flex-wrap:wrap; }
.account-row > div { flex:1 1 14rem; }
.field { display:flex; flex-direction:column; gap:.3rem; }
summary { cursor:pointer; color:var(--c-muted); font-size:.85rem; }
</style>
