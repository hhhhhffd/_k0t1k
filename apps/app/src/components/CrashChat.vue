<script setup lang="ts">
import { Files } from '@lucide/vue'
import { computed, ref, watch } from 'vue'
import { getAiSettings } from '../api/commands'
import type { CrashFileKind } from '../api/crashChat'
import type { AiSettings } from '../api/types'
import { language, t } from '../i18n'
import { chatText } from '../i18n/chat'
import { historyFor, useCrashChatStore } from '../stores/crashChat'
import { errorMessage } from '../utils/format'
import ChatFrame from './ChatFrame.vue'
import ChatFileChoices from './ChatFileChoices.vue'
import ChatFileStrip from './ChatFileStrip.vue'
import { crashArchiveStrings } from './crashArchiveStrings'

const props = defineProps<{ source: string }>()
const emit = defineEmits<{ logs: [draft: string]; configure: [] }>()
const store = useCrashChatStore()
const chat = computed(() => store.thread(props.source))
const labels = computed(() => chatText[language.value])
const settings = ref<AiSettings>()
const settingsError = ref('')
const strip = ref<InstanceType<typeof ChatFileStrip>>()
const selected = computed(() => chat.value.files?.filter(f => chat.value.selected.includes(f.kind)) ?? [])
const messages = computed(() => chat.value.pending ? [...chat.value.messages, chat.value.pending] : chat.value.messages)
const limitedHistory = computed(() => historyFor(chat.value.messages, chat.value.draft).trimmed)
const unavailable = computed(() => {
  const files = chat.value.files
  if (!files || chat.value.fileError) return ''
  if (!files.length) return labels.value.noFiles
  if (!files.some(f => f.kind === 'report')) return labels.value.noReport
  if (!files.some(f => f.kind === 'log')) return labels.value.noLog
  return ''
})
const exit = computed(() => {
  const value = chat.value.exitStatus
  if (!value) return ''
  if (value === 'unknown') return crashArchiveStrings[language.value].unknownExit
  return t.crash.exitCode(value === 'signal' ? null : Number(value))
})
let revision = 0
async function refresh() {
  const current = ++revision
  settingsError.value = ''
  void store.prepare(props.source)
  try { const result = await getAiSettings(); if (current === revision) settings.value = result }
  catch (e) { if (current === revision) { settings.value = undefined; settingsError.value = errorMessage(e) } }
}
watch(() => props.source, refresh, { immediate: true })
function toggle(kind: CrashFileKind) {
  const list = chat.value.selected
  chat.value.selected = list.includes(kind) ? list.filter(f => f !== kind) : [...list, kind]
}
function inspectSent(index: number, n: number) {
  const file = messages.value[index]?.attachments?.[n]
  if (file) strip.value?.inspect(file, true)
}
function send(question = chat.value.draft.trim() || (selected.value.length ? labels.value.crashQuestion : '')) {
  if (settings.value && question) void store.send(props.source, settings.value, question, language.value)
}
</script>

<template>
  <ChatFrame v-model="chat.draft" :messages="messages" :configured="!!settings?.configured" :model="settings?.model" :destination="settings?.destination"
    :busy="!!chat.pending" :cancellable="false" :disabled="chat.loading || (!chat.messages.length && !chat.files) || (!!chat.fileError && !!selected.length)"
    :allow-empty="!!selected.length" :placeholder="labels.crashPlaceholder" inspectable @send="send()" @logs="emit('logs', chat.draft)" @configure="emit('configure')" @preview-attachment="inspectSent">
    <template #empty>
      <Files :size="29" class="mx-auto mb-3 text-accent" aria-hidden="true" />
      <h2 class="text-lg font-semibold">{{ chat.title || labels.crash }}</h2>
      <p v-if="exit" class="mt-1 text-sm text-muted">{{ exit }}</p>
    </template>
    <template #attachments>
      <ChatFileStrip ref="strip" :files="selected" :busy="!!chat.pending" :model="settings?.model" :destination="settings?.destination" :exit-label="exit" @remove="toggle" />
    </template>
    <template #tools="{ close }">
      <ChatFileChoices :files="chat.files ?? []" :selected="chat.selected" :busy="!!chat.pending" @toggle="kind => { toggle(kind); close() }" />
    </template>
    <template #activity>
      <div v-if="chat.sendError" role="alert" class="mt-3 flex flex-wrap items-center gap-2 text-sm"><span class="break-words text-danger">{{ chat.sendError }}</span><button type="button" class="btn" :disabled="!settings?.configured || chat.loading || (!!chat.fileError && !!selected.length)" @click="send(chat.failedQuestion)">{{ labels.retry }}</button><button type="button" class="btn btn-ghost" :disabled="chat.loading" @click="refresh">{{ labels.retryFiles }}</button></div>
    </template>
    <template #hint>
      <p v-if="chat.loading" role="status" class="mb-1.5 text-xs text-muted">{{ labels.loadingFiles }}</p>
      <p v-else-if="chat.fileError" role="alert" class="mb-1.5 break-words text-sm text-danger">{{ chat.fileError }} <button class="btn" @click="refresh">{{ labels.retryFiles }}</button></p>
      <p v-else-if="unavailable" class="mb-1.5 text-xs text-muted">{{ unavailable }}</p>
      <p v-if="settingsError" role="alert" class="mb-1.5 text-sm text-danger">{{ settingsError }} <button class="btn" @click="refresh">{{ labels.retry }}</button></p>
      <p v-if="limitedHistory" class="mb-1.5 text-xs text-muted">{{ labels.contextTrimmed }}</p>
    </template>
  </ChatFrame>
</template>
