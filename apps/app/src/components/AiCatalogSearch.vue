<script setup lang="ts">
import { Sparkles } from '@lucide/vue'
import { ref, useId } from 'vue'
import { aiCatalogQuery, getAiSettings } from '../api/commands'
import type { AiSettings, ResourceKind } from '../api/types'
import { t } from '../i18n'
import { errorMessage } from '../utils/format'

const props = defineProps<{ kind: ResourceKind }>()
const emit = defineEmits<{ query: [string] }>()
const id = useId()
const opened = ref(false)
const loading = ref(false)
const searching = ref(false)
const settings = ref<AiSettings>()
const phrase = ref('')
const error = ref('')

async function toggle() {
  opened.value = !opened.value
  if (!opened.value) return
  error.value = ''
  settings.value = undefined
  loading.value = true
  try {
    settings.value = await getAiSettings()
  } catch (cause) {
    error.value = errorMessage(cause)
  } finally {
    loading.value = false
  }
}

async function search() {
  if (!settings.value?.configured || !phrase.value.trim() || searching.value) return
  searching.value = true
  error.value = ''
  try {
    emit('query', await aiCatalogQuery(settings.value.destination, settings.value.model, phrase.value.trim(), props.kind))
    phrase.value = ''
    opened.value = false
  } catch (cause) {
    error.value = errorMessage(cause)
  } finally {
    searching.value = false
  }
}
</script>

<template>
  <div class="shrink-0">
    <button type="button" class="btn btn-ghost h-7" :aria-expanded="opened" :aria-controls="id" :disabled="searching || loading" @click="toggle">
      <Sparkles :size="14" />{{ t.aiCatalog.title }}
    </button>
    <form v-if="opened" :id="id" class="mt-1 flex min-w-0 flex-col gap-2 rounded-md border border-line bg-surface p-2.5" @submit.prevent="search">
      <p v-if="loading" class="text-[12px] text-muted" role="status">{{ t.common.loading }}</p>
      <template v-else-if="settings?.configured">
        <label class="flex min-w-0 flex-col gap-1">
          <span class="text-[12px] font-medium">{{ t.aiCatalog.description }}</span>
          <input v-model="phrase" class="input min-w-0" :placeholder="t.aiCatalog.example" maxlength="400" :disabled="searching" />
        </label>
        <div class="flex flex-wrap items-center gap-2">
          <button type="submit" class="btn" :disabled="searching || !phrase.trim()">{{ searching ? t.common.loading : t.aiCatalog.search }}</button>
          <span class="min-w-0 flex-1 break-all text-[12px] text-muted">{{ t.aiCatalog.destination }}: {{ settings.destination }} · {{ settings.model }}</span>
        </div>
      </template>
      <p v-else-if="!error" class="text-[12px] text-muted">{{ t.aiCatalog.configure }}</p>
      <p v-if="error" class="break-words text-[12px] text-danger" role="alert">{{ t.ai.error }}: {{ error }}</p>
    </form>
  </div>
</template>
