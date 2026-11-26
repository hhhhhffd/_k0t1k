<script setup lang="ts">
import { ref, watch } from 'vue'
import * as api from '../api/commands'
import type { AiSettings, WorkshopInfo, WorkshopOrigin, WorkshopTarget } from '../api/types'
import { t } from '../i18n'
import { openExternal } from '../utils/external'
import { errorMessage } from '../utils/format'
import ConfirmDialog from './ConfirmDialog.vue'
import SelectMenu from './SelectMenu.vue'

const expanded = ref(false)
const info = ref<WorkshopInfo | null>(null)
const ai = ref<AiSettings>()
const description = ref('')
const target = ref<WorkshopTarget>('1.21.1')
const options = ['1.21.1', '1.20.1'].map(value => ({ value, label: value }))
const origins = ref<WorkshopOrigin[]>()
const busy = ref(false)
const clearing = ref(false)
const confirmClear = ref(false)
const notice = ref('')
const error = ref('')
let revision = 0
watch(target, () => { notice.value = '' })

async function run<T>(request: () => Promise<T>, apply: (value: T) => void) {
  if (busy.value || clearing.value) return
  const id = ++revision
  error.value = ''; notice.value = ''; busy.value = true
  try { const result = await request(); if (id === revision) apply(result) }
  catch (cause) { if (id === revision) error.value = errorMessage(cause) }
  finally { if (id === revision) busy.value = false }
}
function refresh() {
  void run(() => Promise.all([api.workshopStatus(), api.getAiSettings()]), ([current, settings]) => {
    if (info.value?.ticket !== current?.ticket) origins.value = undefined
    info.value = current; ai.value = settings
    if (current?.builtFor) target.value = current.builtFor
  })
}
function toggle() { expanded.value = !expanded.value; if (expanded.value) refresh() }
function setProject(next: WorkshopInfo | null) { if (next) { info.value = next; origins.value = undefined } }
function generate() {
  const settings = ai.value
  if (settings?.configured && description.value.trim()) void run(() => api.workshopGenerate(settings.destination, settings.model, description.value.trim(), target.value), setProject)
}
function build() {
  if (info.value) void run(() => api.workshopBuild(info.value!.ticket, target.value), next => { info.value = next })
}
function exportJar() {
  if (info.value) void run(() => api.workshopExport(info.value!.ticket, target.value), saved => { if (saved) notice.value = t.workshop.exported })
}
function lookup() {
  if (info.value) void run(() => api.workshopOrigin(info.value!.ticket), result => { origins.value = result.matches; error.value = result.errors.join('; ') })
}
async function clear() {
  confirmClear.value = false; clearing.value = true; ++revision
  try {
    await api.workshopClear(); info.value = null; description.value = ''; origins.value = undefined; target.value = '1.21.1'; error.value = ''; notice.value = ''
  } catch (cause) { error.value = errorMessage(cause) }
  finally { busy.value = false; clearing.value = false }
}
</script>

<template>
  <section class="card flex min-w-0 flex-col gap-3 p-4">
    <button type="button" class="flex flex-wrap items-center justify-between gap-2 text-left font-medium" :aria-expanded="expanded" aria-controls="mod-workshop" @click="toggle">{{ t.workshop.title }} <span aria-hidden="true">{{ expanded ? '−' : '+' }}</span></button>
    <div v-if="expanded" id="mod-workshop" class="flex min-w-0 flex-col gap-3">
      <p class="text-muted">{{ t.workshop.intro }}</p>
      <button class="btn self-start" :disabled="busy || clearing" @click="run(api.workshopImport, setProject)">{{ t.workshop.pick }}</button>
      <label class="flex flex-col gap-1"><span>{{ t.workshop.prompt }}</span><textarea v-model="description" class="input min-h-16" maxlength="600" :disabled="busy || clearing" /></label>
      <label class="flex flex-col gap-1"><span>{{ t.workshop.target }}</span><SelectMenu v-model="target" :options="options" :aria-label="t.workshop.target" :disabled="busy || clearing" /></label>
      <p v-if="ai?.configured" class="break-all text-[12px] text-muted">{{ t.aiPack.destination }}: {{ ai.destination }} · {{ ai.model }}</p>
      <p v-else class="text-muted">{{ t.workshop.configure }}</p>
      <div class="flex flex-wrap gap-2"><button class="btn" :disabled="busy || clearing || !ai?.configured || !description.trim()" @click="generate">{{ t.workshop.generate }}</button><button class="btn btn-ghost" :disabled="busy || clearing" @click="refresh">{{ t.workshop.refresh }}</button></div>
      <div v-if="info" class="flex min-w-0 flex-col gap-2 rounded-md border border-line p-3">
        <h3 class="break-all font-medium">{{ info.name }}</h3>
        <p v-if="info.issue" class="break-words text-warn">{{ t.workshop.unavailable }} {{ info.issue }}</p>
        <template v-else>
          <p class="label">{{ t.workshop.recipes }}</p><ul class="list-disc pl-5"><li v-for="(r, index) in info.recipes" :key="index" class="break-all">{{ r }}</li></ul>
          <div class="flex flex-wrap gap-2">
            <button v-if="info.builtFor !== target" class="btn btn-primary" :disabled="busy || clearing" @click="build">{{ t.workshop.build }}</button>
            <button v-else class="btn btn-primary" :disabled="busy || clearing" @click="exportJar">{{ t.workshop.export }}</button>
          </div>
          <p v-if="info.builtFor === target" class="text-muted" role="status">{{ t.workshop.tested }}</p>
        </template>
        <template v-if="info.imported">
          <p class="text-[12px] text-muted">{{ t.workshop.lookupHint }}</p><button class="btn self-start" :disabled="busy || clearing" @click="lookup">{{ t.workshop.lookup }}</button>
          <p v-if="origins && !origins.length && !error" class="text-muted">{{ t.workshop.noMatch }}</p>
          <div v-for="o in origins" :key="o.catalog" class="break-words">{{ o.catalog }} · {{ o.title }} · <button v-if="o.sources" class="text-accent underline" @click="run(() => openExternal(o.sources!), () => {})">{{ t.workshop.source }}</button><span v-else>{{ t.workshop.noSource }}</span></div>
        </template>
      </div>
      <p v-if="busy" role="status" class="text-muted">{{ t.common.loading }}</p><p v-if="error" role="alert" class="break-words text-danger">{{ error }}</p><p v-if="notice" role="status">{{ notice }}</p>
      <button v-if="info || description || busy || error" class="btn btn-ghost self-start" :disabled="clearing" @click="confirmClear = true">{{ t.workshop.clear }}</button>
    </div>
    <ConfirmDialog v-if="confirmClear" :title="t.workshop.clear" :text="t.workshop.clearText" :confirm-label="t.workshop.clear" @close="confirmClear = false" @confirm="clear" />
  </section>
</template>
