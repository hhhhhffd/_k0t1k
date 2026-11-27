<script setup lang="ts">
import { computed, nextTick, onMounted, ref } from 'vue'
import * as api from '../api/commands'
import * as archive from '../api/crashArchive'
import type { ArchivedCrash, CrashArchiveEntry } from '../api/crashArchive'
import type { AiCrashPreview } from '../api/types'
import { language, t } from '../i18n'
import { crashArchiveStrings } from './crashArchiveStrings'
import AiAnswer from './AiAnswer.vue'

const emit = defineEmits<{ configure: [id: string]; listed: [ids: string[]] }>()
const labels = computed(() => crashArchiveStrings[language.value])
const entries = ref<CrashArchiveEntry[]>([])
const loading = ref(false)
const importing = ref(false)
const importResult = ref<archive.ImportCrashResult | null>(null)
const error = ref('')
const search = ref('')
const selectedId = ref<string | null>(null)
const detail = ref<ArchivedCrash | null>(null)
const detailLoading = ref(false)
const detailError = ref('')
const copyStatus = ref<'copied' | 'error' | null>(null)
const tab = ref<'report' | 'log'>('report')
const panel = ref<HTMLElement | null>(null)
type Analysis = { busy: boolean; unconfigured: boolean; preview: AiCrashPreview | null; answer: string; error: string }
const analyses = ref<Record<string, Analysis>>({})
const filtered = computed(() => entries.value.filter(entry => entry.instanceName.toLocaleLowerCase().includes(search.value.toLocaleLowerCase())))
function state(id: string): Analysis {
  return analyses.value[id] ??= { busy: false, unconfigured: false, preview: null, answer: '', error: '' }
}
async function refresh() {
  loading.value = true; error.value = ''
  try {
    entries.value = (await archive.listCrashArchive()).sort((a, b) => b.startedAt.localeCompare(a.startedAt))
    emit('listed', entries.value.map(entry => entry.id))
  } catch (e) { error.value = String(e) }
  finally { loading.value = false }
}
async function importOld() {
  importing.value = true; error.value = ''; importResult.value = null
  try { importResult.value = await archive.importExistingCrashes(); await refresh() }
  catch (e) { error.value = String(e) }
  finally { importing.value = false }
}
async function select(id: string) {
  selectedId.value = id; detail.value = null; detailError.value = ''; detailLoading.value = true; tab.value = 'report'; copyStatus.value = null
  try {
    const result = await archive.getCrashArchive(id)
    if (selectedId.value === id) detail.value = result
  } catch (e) { if (selectedId.value === id) detailError.value = String(e) }
  finally { if (selectedId.value === id) detailLoading.value = false }
}
async function copyCurrent() {
  const text = tab.value === 'report' ? detail.value?.crashReport : detail.value?.log
  if (!text) return
  try { await navigator.clipboard.writeText(text); copyStatus.value = 'copied' }
  catch { copyStatus.value = 'error' }
}
async function prepare(id: string) {
  const item = state(id)
  item.busy = true; item.error = ''; item.unconfigured = false; item.preview = null; item.answer = ''
  try {
    const settings = await api.getAiSettings()
    if (!settings.configured) item.unconfigured = true
    else item.preview = await archive.prepareArchivedCrash(id)
  } catch (e) { item.error = String(e) } finally { item.busy = false }
}
async function send(id: string) {
  const item = state(id)
  if (!item.preview || item.busy) return
  item.busy = true; item.error = ''
  try { item.answer = await archive.analyzeArchivedCrash(id, item.preview, language.value) }
  catch (e) { item.error = String(e) } finally { item.busy = false }
}
async function resume(id: string) {
  await refresh()
  await select(id)
  await nextTick()
  panel.value?.scrollIntoView({ block: 'center' })
  panel.value?.focus({ preventScroll: true })
  if (detail.value?.id === id) await prepare(id)
}
defineExpose({ resume, refresh })
onMounted(refresh)
</script>

<template>
  <section class="flex min-w-0 flex-col gap-3" :aria-label="labels.title">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h3 class="font-semibold">{{ labels.title }}</h3>
      <div class="flex gap-2">
        <button class="btn h-7 text-[12px]" :disabled="importing" @click="importOld">{{ importing ? labels.importing : labels.findOld }}</button>
        <button class="btn h-7 text-[12px]" :disabled="loading" @click="refresh">{{ labels.refresh }}</button>
      </div>
    </div>
    <div v-if="importResult" role="status" class="text-[12px] text-muted">
      {{ labels.imported }}: {{ importResult.imported }} · {{ labels.skipped }}: {{ importResult.skipped }}
      <p v-for="(item, index) in importResult.errors" :key="index" class="break-words text-danger">{{ labels.importErrors }}: {{ item }}</p>
    </div>
    <p v-if="loading && !entries.length" class="text-muted">{{ labels.loading }}</p>
    <div v-if="error" role="alert" class="text-danger text-[12px]">{{ error }} <button class="btn h-7" @click="refresh">{{ labels.retry }}</button></div>
    <p v-if="!loading && !error && !entries.length" class="text-muted">{{ labels.empty }}</p>
    <template v-if="entries.length">
      <input v-model="search" class="input w-full" :placeholder="labels.search" :aria-label="labels.search" />
      <div class="grid min-w-0 gap-3 md:grid-cols-[minmax(12rem,1fr)_minmax(0,2fr)]">
        <ul class="flex max-h-96 flex-col gap-1 overflow-auto">
          <li v-for="entry in filtered" :key="entry.id">
            <button class="w-full rounded border px-3 py-2 text-left text-[12px]" :class="selectedId === entry.id ? 'border-accent bg-raised' : 'border-line'" :aria-pressed="selectedId === entry.id" @click="select(entry.id)">
              <span class="block break-words font-semibold">{{ entry.instanceName }}</span>
              <span class="text-muted">{{ new Date(entry.startedAt).toLocaleString(language) }} · {{ entry.source === 'imported' ? labels.unknownExit : t.crash.exitCode(entry.exitCode) }}</span>
            </button>
          </li>
          <li v-if="!filtered.length" class="text-muted text-[12px]">{{ labels.noResults }}</li>
        </ul>
        <div ref="panel" tabindex="-1" class="min-w-0 rounded-lg border border-line bg-raised p-3">
          <p v-if="!selectedId" class="text-muted">{{ labels.select }}</p>
          <p v-else-if="detailLoading" class="text-muted">{{ labels.loading }}</p>
          <div v-else-if="detailError" role="alert" class="break-words text-danger">{{ detailError }} <button class="btn h-7" @click="select(selectedId!)">{{ labels.retry }}</button></div>
          <template v-else-if="detail">
            <h4 class="break-words font-semibold">{{ detail.instanceName }}</h4>
            <div role="tablist" class="my-2 flex flex-wrap gap-2">
              <button role="tab" class="btn h-7 text-[12px]" :class="tab === 'report' && 'btn-primary'" :aria-selected="tab === 'report'" @click="tab = 'report'; copyStatus = null">{{ labels.report }}</button>
              <button role="tab" class="btn h-7 text-[12px]" :class="tab === 'log' && 'btn-primary'" :aria-selected="tab === 'log'" @click="tab = 'log'; copyStatus = null">{{ labels.log }}</button>
            </div>
            <p v-if="detail.source === 'imported' && !detail.hasProvenLog" class="mb-2 text-[12px] text-muted">{{ labels.noProvenLog }}</p>
            <p v-if="tab === 'report' ? detail.reportTruncated : detail.logTruncated" class="mb-2 text-[12px] text-muted">{{ labels.truncated }}</p>
            <pre role="tabpanel" class="selectable max-h-80 overflow-auto whitespace-pre-wrap break-all rounded bg-base p-2 text-[12px]">{{ tab === 'report' ? detail.crashReport || labels.noReport : detail.log || labels.noLog }}</pre>
            <button class="btn mt-2 h-7 text-[12px]" :disabled="!(tab === 'report' ? detail.crashReport : detail.log)" @click="copyCurrent">{{ labels.copy }}</button>
            <span v-if="copyStatus" role="status" class="ml-2 text-[12px]" :class="copyStatus === 'error' && 'text-danger'">{{ copyStatus === 'copied' ? labels.copied : labels.copyError }}</span>
            <slot name="actions" :id="detail.id" />
            <button class="btn mt-3 h-7 text-[12px]" :disabled="state(detail.id).busy" @click="prepare(detail.id)">{{ state(detail.id).busy && !state(detail.id).preview ? t.ai.preparing : t.ai.analyze }}</button>
            <div v-if="state(detail.id).unconfigured" class="mt-2 flex flex-wrap items-center gap-2 text-[12px] text-muted">
              <span>{{ t.ai.notConfigured }}</span><button class="btn h-7" @click="emit('configure', `archive:${detail.id}`)">{{ t.ai.configure }}</button>
            </div>
            <template v-if="state(detail.id).preview">
              <details class="mt-2 min-w-0 text-[12px]" open>
                <summary class="cursor-pointer font-medium">{{ t.ai.preview }}</summary>
                <p class="my-2 break-all text-muted">{{ t.ai.destination }} ({{ state(detail.id).preview!.local ? t.ai.local : t.ai.remote }}): {{ state(detail.id).preview!.destination }}</p>
                <p class="mb-2 break-all text-muted">{{ t.ai.model }}: {{ state(detail.id).preview!.model }}</p>
                <pre class="selectable max-h-48 overflow-auto whitespace-pre-wrap break-all rounded bg-base p-2">{{ state(detail.id).preview!.text }}</pre>
              </details>
              <button class="btn mt-2 h-7 text-[12px]" :disabled="state(detail.id).busy" @click="send(detail.id)">{{ state(detail.id).busy ? t.ai.sending : state(detail.id).error ? t.ai.retry : t.ai.send }}</button>
              <AiAnswer v-if="state(detail.id).answer" :source="state(detail.id).answer" />
            </template>
            <p v-if="state(detail.id).error" role="alert" class="break-words text-[12px] text-danger">{{ t.ai.error }}: {{ state(detail.id).error }}</p>
          </template>
        </div>
      </div>
    </template>
  </section>
</template>
