<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import * as api from '../api/commands'
import type { AiProvider, AiSettings } from '../api/types'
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
const dirty = computed(() => !saved.value || key.value !== '' || draft.value.provider !== saved.value.provider || draft.value.endpoint !== saved.value.endpoint || draft.value.model !== saved.value.model)
// An unsaved credential is only for the destination the user entered it for.
watch(() => draft.value.endpoint, () => { key.value = '' }, { flush: 'sync' })
function selectProvider(value: string) {
  if (!(value in presets)) return
  draft.value.provider = value as AiProvider
  draft.value.endpoint = presets[draft.value.provider].replace('{model}', encodeURIComponent(draft.value.model) || '{model}')
  status.value = ''
}
watch(() => draft.value.model, (model, previous) => {
  if (draft.value.provider !== 'gemini' && draft.value.provider !== 'geminiVertex') return
  const oldModels = previous ? [encodeURIComponent(previous)] : ['{model}', '%7Bmodel%7D']
  const marker = oldModels.map((value) => `/models/${value}:generateContent`).find((value) => draft.value.endpoint.includes(value))
  if (marker) draft.value.endpoint = draft.value.endpoint.replace(marker, `/models/${encodeURIComponent(model.trim()) || '{model}'}:generateContent`)
})
async function load() {
  busy.value = true
  try {
    saved.value = await api.getAiSettings()
    draft.value = { provider: saved.value.provider, endpoint: saved.value.endpoint, model: saved.value.model }
  } catch (e) { error.value = String(e) } finally { busy.value = false }
}
async function save(clear = false) {
  busy.value = true; error.value = ''; status.value = ''
  try {
    saved.value = await api.saveAiSettings({ ...draft.value }, clear ? '' : key.value || null)
    draft.value = { provider: saved.value.provider, endpoint: saved.value.endpoint, model: saved.value.model }
    key.value = ''
    status.value = t.ai.saved
  } catch (e) { error.value = String(e) } finally { busy.value = false }
}
async function test() {
  busy.value = true; error.value = ''; status.value = ''
  try { await api.aiTestConnection(); status.value = t.ai.tested }
  catch (e) { error.value = String(e) } finally { busy.value = false }
}
onMounted(load)
</script>

<template>
  <section class="card flex min-w-0 flex-col gap-3 p-4">
    <label class="flex flex-col gap-1"><span class="font-medium">{{ t.ai.provider }}</span><SelectMenu :model-value="draft.provider" :options="options" :aria-label="t.ai.provider" :disabled="busy" @update:model-value="selectProvider" /></label>
    <label class="flex flex-col gap-1"><span class="font-medium">{{ t.ai.model }}</span><input v-model="draft.model" class="input" autocomplete="off" :disabled="busy" /></label>
    <label class="flex flex-col gap-1"><span class="font-medium">{{ t.ai.endpoint }}</span><input v-model="draft.endpoint" class="input" autocomplete="off" :disabled="busy" /></label>
    <p v-if="draft.provider === 'geminiVertex'" class="text-[12px] text-muted">{{ t.ai.vertexHint }}</p>
    <label class="flex flex-col gap-1"><span class="font-medium">{{ t.ai.key }}</span><input v-model="key" type="password" class="input" autocomplete="new-password" :disabled="busy" /></label>
    <p class="text-[12px] text-faint">{{ t.ai.keyHint }}</p>
    <p v-if="saved?.hasKey" class="text-[12px] text-muted">{{ t.ai.savedKey }}</p>
    <div class="flex flex-wrap gap-2">
      <button class="btn btn-primary" :disabled="busy || !saved" @click="save()">{{ t.ai.save }}</button>
      <button class="btn" :disabled="busy || dirty || !saved?.configured" :title="dirty ? t.ai.unsaved : ''" @click="test">{{ t.ai.test }}</button>
      <button v-if="saved?.hasKey" class="btn btn-ghost" :disabled="busy || dirty" @click="save(true)">{{ t.ai.clearKey }}</button>
    </div>
    <p v-if="status" role="status" class="text-[12px] text-muted">{{ status }}</p>
    <p v-if="error" role="alert" class="break-words text-[12px] text-danger">{{ t.ai.error }}: {{ error }}</p>
  </section>
</template>
