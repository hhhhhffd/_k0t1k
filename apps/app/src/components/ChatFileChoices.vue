<script setup lang="ts">
import { Check, FileText } from '@lucide/vue'
import type { CrashFile, CrashFileKind } from '../api/crashChat'
import { language } from '../i18n'
import { chatText } from '../i18n/chat'
defineProps<{ files: readonly CrashFile[]; selected: readonly CrashFileKind[]; busy?: boolean }>()
const emit = defineEmits<{ toggle: [kind: CrashFileKind] }>()
</script>

<template>
  <div v-if="files.length" class="mb-1 border-b border-line pb-1">
    <p class="px-2 py-1 text-xs font-medium text-muted">{{ chatText[language].attachAgain }}</p>
    <button v-for="file in files" :key="file.kind" type="button" class="tool w-full" :aria-pressed="selected.includes(file.kind)" :disabled="busy" @click="emit('toggle', file.kind)"><FileText :size="15" aria-hidden="true" /><span class="truncate">{{ file.name }}</span><Check v-if="selected.includes(file.kind)" :size="14" class="ml-auto text-accent" aria-hidden="true" /></button>
  </div>
</template>
