<script setup lang="ts">
import { FileText, ScrollText, X } from '@lucide/vue'
import { computed, ref } from 'vue'
import type { CrashFile, CrashFileKind } from '../api/crashChat'
import { language } from '../i18n'
import { chatText } from '../i18n/chat'
import { crashArchiveStrings } from './crashArchiveStrings'
import ModalDialog from './ModalDialog.vue'

const props = defineProps<{ files: readonly CrashFile[]; busy?: boolean; model?: string; destination?: string; exitLabel?: string }>()
const emit = defineEmits<{ remove: [kind: CrashFileKind] }>()
const labels = computed(() => chatText[language.value])
const archiveLabels = computed(() => crashArchiveStrings[language.value])
const inspection = ref<{ file: CrashFile; sent: boolean | 'archive' } | null>(null)
const copied = ref<'copied' | 'error' | ''>('')
function inspect(file: CrashFile, sent: boolean | 'archive' = false) { copied.value = ''; inspection.value = { file, sent } }
async function copy() {
  if (!inspection.value) return
  try { await navigator.clipboard.writeText(inspection.value.file.text); copied.value = 'copied' }
  catch { copied.value = 'error' }
}
defineExpose({ inspect })
</script>

<template>
  <div v-if="files.length" class="flex flex-wrap gap-2 px-1 py-1" :aria-label="labels.attachAgain">
    <div v-for="file in files" :key="file.kind" class="attachment" :data-file-kind="file.kind">
      <button type="button" class="attachment-open" :aria-label="`${labels.preview}: ${file.name}`" @click="inspect(file)">
        <component :is="file.kind === 'report' ? FileText : ScrollText" :size="18" class="shrink-0 text-accent" aria-hidden="true" />
        <span class="min-w-0 text-left"><strong class="block truncate text-xs">{{ file.name }}</strong><span class="block truncate text-[11px] text-muted">{{ labels[file.kind] }}<template v-if="file.truncated"> · {{ labels.truncated }}</template></span></span>
      </button>
      <button type="button" class="remove-file" :aria-label="`${labels.remove}: ${file.name}`" :disabled="busy" @click="emit('remove', file.kind)"><X :size="14" aria-hidden="true" /></button>
    </div>
  </div>
  <ModalDialog v-if="inspection" :title="inspection.file.name" size="lg" @close="inspection = null">
    <p class="mb-1 text-sm text-muted">{{ inspection.sent === 'archive' ? labels.previewArchived : inspection.sent ? labels.previewSent : labels.previewNote }}</p>
    <p v-if="!inspection.sent && props.destination" class="mb-2 break-all text-xs text-muted">{{ labels.recipient }}: {{ model }} · {{ destination }}</p>
    <p v-if="exitLabel" class="mb-1 text-xs text-muted">{{ exitLabel }}</p>
    <p v-if="inspection.file.truncated" class="mb-1 text-xs text-warn">{{ labels.truncated }}</p>
    <pre class="selectable max-h-[55dvh] overflow-auto whitespace-pre-wrap break-all rounded bg-base p-3 text-xs">{{ inspection.file.text }}</pre>
    <template #footer><span v-if="copied" role="status" class="mr-auto text-xs text-muted">{{ copied === 'copied' ? archiveLabels.copied : archiveLabels.copyError }}</span><button type="button" class="btn" @click="copy">{{ archiveLabels.copy }}</button></template>
  </ModalDialog>
</template>

<style scoped>
.attachment { display: flex; align-items: center; max-width: min(100%, 19rem); min-width: 0; border: 1px solid var(--c-line); border-radius: .65rem; background: var(--c-raised); }
.attachment-open { display: flex; align-items: center; gap: .55rem; min-width: 0; padding: .4rem .25rem .4rem .6rem; border-radius: .6rem; }
.attachment-open:hover strong { text-decoration: underline; }
.remove-file { display: grid; place-items: center; width: 1.9rem; height: 1.9rem; flex-shrink: 0; margin-right: .15rem; border-radius: .4rem; color: var(--c-muted); }
.remove-file:hover:not(:disabled) { background: var(--c-hover); color: var(--c-fg); }
</style>
