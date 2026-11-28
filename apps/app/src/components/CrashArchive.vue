<script setup lang="ts">
import { FileSearch } from '@lucide/vue'
import { computed, onMounted, ref } from 'vue'
import * as archive from '../api/crashArchive'
import type { ArchivedCrash, CrashArchiveEntry } from '../api/crashArchive'
import { language, t } from '../i18n'
import { chatText } from '../i18n/chat'
import { crashArchiveStrings } from './crashArchiveStrings'
import ModalDialog from './ModalDialog.vue'

const emit = defineEmits<{ open: [source: string, title: string]; listed: [ids: string[]] }>()
const labels = computed(() => crashArchiveStrings[language.value])
const chat = computed(() => chatText[language.value])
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
const filtered = computed(() => entries.value.filter(entry => entry.instanceName.toLocaleLowerCase().includes(search.value.toLocaleLowerCase())))
const linkedLog = (e: CrashArchiveEntry) => e.source === 'live' || e.hasProvenLog === true || (!e.source && e.sessionId != null)
const original = computed(() => tab.value === 'report' ? detail.value?.crashReport : detail.value && linkedLog(detail.value) ? detail.value.log : null)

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
async function inspect(id: string) {
  selectedId.value = id; detail.value = null; detailError.value = ''; detailLoading.value = true; tab.value = 'report'; copyStatus.value = null
  try {
    const result = await archive.getCrashArchive(id)
    if (selectedId.value === id) { detail.value = result; tab.value = !result.crashReport && linkedLog(result) && result.log ? 'log' : 'report' }
  } catch (e) { if (selectedId.value === id) detailError.value = String(e) }
  finally { if (selectedId.value === id) detailLoading.value = false }
}
async function copyCurrent() {
  const text = original.value
  if (!text) return
  try { await navigator.clipboard.writeText(text); copyStatus.value = 'copied' }
  catch { copyStatus.value = 'error' }
}
defineExpose({ refresh })
onMounted(refresh)
</script>

<template>
  <section class="flex min-w-0 flex-col gap-3" :aria-label="labels.title">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <p class="text-sm text-muted">{{ chat.waitingArchive }}</p>
      <div class="flex flex-wrap gap-2">
        <button type="button" class="btn h-7 text-xs" :disabled="importing" @click="importOld">{{ importing ? labels.importing : labels.findOld }}</button>
        <button type="button" class="btn h-7 text-xs" :disabled="loading" @click="refresh">{{ labels.refresh }}</button>
      </div>
    </div>
    <div v-if="importResult" role="status" class="text-xs text-muted">
      {{ labels.imported }}: {{ importResult.imported }} · {{ labels.skipped }}: {{ importResult.skipped }}
      <p v-for="(item, index) in importResult.errors" :key="index" class="break-words text-danger">{{ labels.importErrors }}: {{ item }}</p>
    </div>
    <p v-if="loading && !entries.length" class="text-muted">{{ labels.loading }}</p>
    <div v-if="error" role="alert" class="text-xs text-danger">{{ error }} <button type="button" class="btn h-7" @click="refresh">{{ labels.retry }}</button></div>
    <p v-if="!loading && !error && !entries.length" class="text-muted">{{ labels.empty }}</p>
    <template v-if="entries.length">
      <input v-model="search" class="input w-full" :placeholder="labels.search" :aria-label="labels.search" />
      <ul class="flex flex-col gap-1.5">
        <li v-for="entry in filtered" :key="entry.id" class="flex min-w-0 items-center rounded-lg border border-line bg-raised">
          <button type="button" class="min-w-0 flex-1 rounded-lg px-3 py-2 text-left hover:bg-base focus-visible:outline focus-visible:outline-accent" :aria-label="`${chat.openCrash}: ${entry.instanceName}`" @click="emit('open', `archive:${entry.id}`, entry.instanceName)">
            <span class="block break-words font-semibold">{{ entry.instanceName }}</span>
            <span class="block text-xs text-muted">{{ new Date(entry.startedAt).toLocaleString(language) }} · {{ entry.exitCode == null && entry.source === 'imported' ? labels.unknownExit : t.crash.exitCode(entry.exitCode) }}</span>
            <span class="block text-xs text-muted">{{ entry.hasCrashReport ? chat.report : labels.noReport }} · {{ linkedLog(entry) ? labels.linkedLog : labels.unlinkedLog }}</span>
          </button>
          <button type="button" class="btn btn-ghost btn-icon mx-2 shrink-0" :aria-label="`${chat.inspectOriginal}: ${entry.instanceName}`" :title="chat.inspectOriginal" @click="inspect(entry.id)"><FileSearch :size="16" aria-hidden="true" /></button>
        </li>
        <li v-if="!filtered.length" class="text-xs text-muted">{{ labels.noResults }}</li>
      </ul>
    </template>
    <ModalDialog v-if="selectedId" :title="chat.localFiles" size="lg" @close="selectedId = null; detail = null">
      <p class="mb-3 text-xs text-muted">{{ chat.originalNote }}</p>
      <p v-if="detailLoading" class="text-muted">{{ labels.loading }}</p>
      <div v-else-if="detailError" role="alert" class="break-words text-danger">{{ detailError }} <button type="button" class="btn h-7" @click="inspect(selectedId!)">{{ labels.retry }}</button></div>
      <template v-else-if="detail">
        <h4 class="break-words font-semibold">{{ detail.instanceName }}</h4>
        <div class="my-2 flex flex-wrap gap-2">
          <button v-if="detail.crashReport" type="button" class="btn h-7 text-xs" :class="tab === 'report' && 'btn-primary'" :aria-pressed="tab === 'report'" @click="tab = 'report'; copyStatus = null">{{ labels.report }}</button>
          <button v-if="linkedLog(detail) && detail.log" type="button" class="btn h-7 text-xs" :class="tab === 'log' && 'btn-primary'" :aria-pressed="tab === 'log'" @click="tab = 'log'; copyStatus = null">{{ labels.log }}</button>
        </div>
        <p v-if="detail.source === 'imported' && !detail.hasProvenLog" class="mb-2 text-xs text-muted">{{ labels.noProvenLog }}</p>
        <p v-if="tab === 'report' ? detail.reportTruncated : detail.logTruncated" class="mb-2 text-xs text-muted">{{ labels.truncated }}</p>
        <pre class="selectable max-h-80 overflow-auto whitespace-pre-wrap break-all rounded bg-base p-2 text-xs">{{ original || (tab === 'report' ? labels.noReport : labels.noLog) }}</pre>
        <button type="button" class="btn mt-2 h-7 text-xs" :disabled="!original" @click="copyCurrent">{{ labels.copy }}</button>
        <span v-if="copyStatus" role="status" class="ml-2 text-xs" :class="copyStatus === 'error' && 'text-danger'">{{ copyStatus === 'copied' ? labels.copied : labels.copyError }}</span>
      </template>
    </ModalDialog>
  </section>
</template>
