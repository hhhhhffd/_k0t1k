<script setup lang="ts">
import { Files } from '@lucide/vue'
import { computed, ref, watch } from 'vue'
import { getAiSettings } from '../api/commands'
import type { CrashFileKind } from '../api/crashChat'
import type { AiSettings } from '../api/types'
import { language, t } from '../i18n'
import { chatText } from '../i18n/chat'
import { historyFor, useCrashChatStore } from '../stores/crashChat'
import { useChatSessionsStore } from '../stores/chatSessions'
import { errorMessage } from '../utils/format'
import ChatFrame from './ChatFrame.vue'
import ChatFileChoices from './ChatFileChoices.vue'
import ChatFileStrip from './ChatFileStrip.vue'
import { crashArchiveStrings } from './crashArchiveStrings'

const props = defineProps<{ sessionId: string }>()
const emit = defineEmits<{ logs: [draft: string]; configure: [] }>()
const store = useCrashChatStore(), sessions = useChatSessionsStore()
// AiView keys this component by session ID. Even a delayed answer belongs to this record only.
const id = props.sessionId, session = sessions.record(id)
const chat = store.thread(id)
const draft = computed({ get: () => store.draft(id), set: text => store.edit(id, text) })
const labels = computed(() => chatText[language.value])
const settings = ref<AiSettings>()
const settingsError = ref('')
const strip = ref<InstanceType<typeof ChatFileStrip>>()
const kinds = computed(() => store.kinds(id))
const selected = computed(() => chat.files?.filter(f => kinds.value.includes(f.kind)) ?? [])
const messages = computed(() => {
  const saved = session.data.messages.map((m, i) => ({ ...m, attachments: m.attachments?.map((a, n) => ({ ...a, previewable: !!chat.sentFiles.get(i)?.[n] || !!chat.files?.some(f => f.kind === a.kind && f.name === a.name) })) }))
  return chat.pending ? [...saved, chat.pending] : saved
})
const limitedHistory = computed(() => historyFor(session.data.messages, draft.value).trimmed)
const unavailable = computed(() => {
  const files = chat.files
  if (!session.sourceAvailable) return labels.value.pastLive
  if (!files || chat.fileError) return ''
  if (!files.length) return labels.value.noFiles
  if (!files.some(f => f.kind === 'report')) return labels.value.noReport
  if (!files.some(f => f.kind === 'log')) return labels.value.noLog
  return ''
})
const exit = computed(() => {
  const value = chat.exitStatus
  if (!value) return ''
  if (value === 'unknown') return crashArchiveStrings[language.value].unknownExit
  return t.crash.exitCode(value === 'signal' ? null : Number(value))
})
let revision = 0
async function refresh() {
  const current = ++revision
  settingsError.value = ''
  void store.prepare(id)
  try { const result = await getAiSettings(); if (current === revision) settings.value = result }
  catch (e) { if (current === revision) { settings.value = undefined; settingsError.value = errorMessage(e) } }
}
watch(() => props.sessionId, refresh, { immediate: true })
function toggle(kind: CrashFileKind) { store.toggle(id, kind) }
function inspectSent(index: number, n: number) {
  const saved = chat.sentFiles.get(index)?.[n] ?? (index === session.data.messages.length ? chat.pending?.attachments[n] : undefined)
  if (saved) { strip.value?.inspect(saved, true); return }
  const info = session.data.messages[index]?.attachments?.[n]
  const file = chat.files?.find(f => f.kind === info?.kind && f.name === info?.name)
  if (file) strip.value?.inspect(file, 'archive')
}
function send(question = draft.value.trim() || (selected.value.length ? labels.value.crashQuestion : '')) {
  if (settings.value && question) void store.send(id, settings.value, question, language.value)
}
</script>

<template>
  <ChatFrame v-model="draft" :messages="messages" :configured="!!settings?.configured" :model="settings?.model" :destination="settings?.destination"
    :busy="!!chat.pending" :cancellable="false" :disabled="chat.loading || (!session.data.messages.length && !chat.files) || (!!chat.fileError && !!selected.length)"
    :allow-empty="!!selected.length" :placeholder="labels.crashPlaceholder" inspectable @send="send()" @logs="emit('logs', draft)" @configure="emit('configure')" @settings="v => settings = v" @preview-attachment="inspectSent">
    <template #empty>
      <Files :size="29" class="mx-auto mb-3 text-accent" aria-hidden="true" />
      <h2 class="text-lg font-semibold">{{ session.title || labels.crash }}</h2>
      <p v-if="exit" class="mt-1 text-sm text-muted">{{ exit }}</p>
    </template>
    <template #attachments>
      <ChatFileStrip ref="strip" :files="selected" :busy="!!chat.pending" :model="settings?.model" :destination="settings?.destination" :exit-label="exit" @remove="toggle" />
    </template>
    <template #tools="{ close }">
      <ChatFileChoices :files="chat.files ?? []" :selected="kinds" :busy="!!chat.pending" @toggle="kind => { toggle(kind); close() }" />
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
