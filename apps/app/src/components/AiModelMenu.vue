<script setup lang="ts">
import { Check, ChevronDown, RefreshCw, Settings2 } from '@lucide/vue'
import { computed, onBeforeUnmount, ref, useId, watch } from 'vue'
import * as api from '../api/commands'
import type { AiModelInfo, AiSettings } from '../api/types'
import { t } from '../i18n'
import { errorMessage } from '../utils/format'

const props = defineProps<{ model?: string; destination?: string; disabled?: boolean }>()
const emit = defineEmits<{ changed: [settings: AiSettings]; configure: [] }>()

const root = ref<HTMLElement>()
const open = ref(false)
const models = ref<AiModelInfo[]>([])
const loading = ref(false)
const saving = ref(false)
const error = ref('')
const popupId = useId()
const host = computed(() => {
  try { return new URL(props.destination ?? '').host } catch { return props.destination }
})
let listRevision = 0

function close() { open.value = false }
function onOutside(event: PointerEvent) { if (!root.value?.contains(event.target as Node)) close() }
function onEscape(event: KeyboardEvent) {
  if (event.key !== 'Escape' || !open.value) return
  event.preventDefault(); event.stopPropagation(); close()
}
watch(open, value => {
  if (value) document.addEventListener('pointerdown', onOutside)
  else document.removeEventListener('pointerdown', onOutside)
})
onBeforeUnmount(() => document.removeEventListener('pointerdown', onOutside))

async function load() {
  const revision = ++listRevision
  loading.value = true; error.value = ''
  try {
    const found = await api.listAiModels()
    if (revision === listRevision) models.value = found
  } catch (cause) {
    if (revision === listRevision) { models.value = []; error.value = errorMessage(cause) }
  } finally {
    if (revision === listRevision) loading.value = false
  }
}

async function toggle() {
  if (open.value) { close(); return }
  open.value = true
  await load()
}

// Only the model changes: the provider, endpoint and saved key stay as they are on the server.
async function choose(id: string) {
  if (saving.value) return
  if (id === props.model) { close(); return }
  saving.value = true; error.value = ''
  try {
    const current = await api.getAiSettings()
    const saved = await api.saveAiSettings({ provider: current.provider, endpoint: current.endpoint, model: id }, null)
    emit('changed', saved)
    close()
  } catch (cause) {
    error.value = errorMessage(cause)
  } finally {
    saving.value = false
  }
}
</script>

<template>
  <div ref="root" class="relative flex min-w-0 flex-1" @keydown="onEscape">
    <button type="button" class="model-button" :disabled="disabled" :aria-expanded="open" :aria-controls="popupId" :aria-label="`${t.ai.model}: ${model || '—'}`" :title="[model, destination].filter(Boolean).join(' · ') || t.ai.model" @click="toggle">
      <Settings2 :size="14" class="shrink-0" aria-hidden="true" /><span class="min-w-0 text-left"><span class="block truncate">{{ model || t.ai.selectModel }}</span><small v-if="host" class="mobile-host truncate">{{ host }}</small></span><ChevronDown :size="12" class="shrink-0" aria-hidden="true" />
    </button>
    <div v-if="open" :id="popupId" class="model-pop card" role="group" :aria-label="t.ai.model">
      <div class="flex items-center justify-between gap-2 px-2 py-1">
        <strong class="text-xs">{{ t.ai.model }}</strong>
        <button type="button" class="btn btn-ghost" :disabled="loading || saving" @click="load"><RefreshCw :size="13" :class="loading && 'motion-safe:animate-spin'" aria-hidden="true" />{{ t.ai.refreshModels }}</button>
      </div>
      <p v-if="loading" role="status" class="px-2 py-1 text-xs text-muted">{{ t.ai.loadingModels }}</p>
      <p v-else-if="error" role="alert" class="break-words px-2 py-1 text-xs text-danger">{{ error }}</p>
      <p v-else-if="!models.length" class="px-2 py-1 text-xs text-muted">{{ t.ai.noModels }}</p>
      <div v-else class="model-list">
        <button v-for="m in models" :key="m.id" type="button" class="tool w-full" :disabled="saving" :aria-pressed="m.id === model" @click="choose(m.id)">
          <span class="min-w-0 flex-1 truncate text-left">{{ m.displayName || m.id }}</span><Check v-if="m.id === model" :size="14" class="shrink-0 text-accent" aria-hidden="true" />
        </button>
      </div>
      <p v-if="error && !loading && models.length" role="alert" class="break-words px-2 py-1 text-xs text-danger">{{ error }}</p>
      <button type="button" class="tool w-full" @click="close(); emit('configure')"><Settings2 :size="13" aria-hidden="true" />{{ t.ai.configure }}</button>
    </div>
  </div>
</template>

<style scoped>
.model-button { display: inline-flex; flex: 1 1 auto; align-items: center; gap: .35rem; min-width: 0; min-height: 2rem; border-radius: .45rem; padding: .2rem .4rem; color: var(--c-muted); font-size: .8rem; }
.model-button:hover, .model-button[aria-expanded=true] { color: var(--c-fg); }
.model-pop { position: absolute; z-index: 25; bottom: calc(100% + .55rem); left: 0; width: min(20rem, 82vw); padding: .3rem; box-shadow: var(--shadow-pop); }
.model-list { display: flex; flex-direction: column; max-height: min(18rem, 50dvh); overflow-y: auto; }
.mobile-host { display: none; }
@media (max-width: 620px) { .mobile-host { display: block; font-size: .65rem; } }
</style>
