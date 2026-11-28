<script setup lang="ts">
import { Archive, ArrowLeft, MessageSquare, Settings } from '@lucide/vue'
import { computed, nextTick, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import AiSettings from '../components/AiSettings.vue'
import CrashChat from '../components/CrashChat.vue'
import CrashDialog from '../components/CrashDialog.vue'
import JavaWorkshop from '../components/JavaWorkshop.vue'
import ModalDialog from '../components/ModalDialog.vue'
import { language, t } from '../i18n'
import { chatText } from '../i18n/chat'
import { crashKey, useCrashChatStore } from '../stores/crashChat'

const route = useRoute()
const router = useRouter()
const chats = useCrashChatStore()
const labels = computed(() => chatText[language.value])
const heading = ref<HTMLElement>()
const workshop = ref<InstanceType<typeof JavaWorkshop>>()
const picking = ref<{ draft: string; projectRevision: number | null } | null>(null)
const returnButton = ref<HTMLButtonElement>()
const ready = ref(false)
const resumeKey = computed(() => route.query.resume === 'workshop' ? 'workshop' : crashKey(route.query.resume))
const source = computed(() => crashKey(route.query.chat) ?? crashKey(resumeKey.value) ?? (!route.hash && !resumeKey.value ? chats.lastSource : null))
const screen = computed(() => {
  if (route.hash === '#connection' || (!route.hash && resumeKey.value)) return 'connection'
  if (route.hash === '#crash') return 'archive'
  if (source.value) return 'diagnosis'
  return 'workshop'
})
const isChat = computed(() => screen.value === 'workshop' || screen.value === 'diagnosis')
const title = computed(() => screen.value === 'archive' ? t.aiPage.crashArchive : screen.value === 'connection' ? t.aiPage.modelSettings : screen.value === 'diagnosis' ? labels.value.crash : t.settings.sections.ai)
const visitedWorkshop = ref(false)
watch([screen, source], ([view, key]) => {
  if (route.name !== 'ai') return
  if (view === 'workshop') { visitedWorkshop.value = true; chats.lastSource = null }
  else if (view === 'diagnosis') chats.lastSource = key
}, { immediate: true })
const chatLocation = computed(() => ({ name: 'ai', query: source.value ? { chat: source.value } : {} }))
const archiveLocation = computed(() => ({ ...chatLocation.value, hash: '#crash' }))
const connectionLocation = computed(() => ({ name: 'ai', hash: '#connection', query: { resume: source.value ?? 'workshop' } }))
const returnLabel = computed(() => resumeKey.value === 'workshop' ? t.aiPage.toWorkshop : t.ai.reopen)

function pickLogs(draft: string, projectRevision: number | null = null) {
  picking.value = { draft, projectRevision }
  void router.push(archiveLocation.value)
}
async function openCrashChat(key: string, name: string) {
  const id = crashKey(key)
  if (!id) return
  const intent = picking.value
  picking.value = null
  if (intent && intent.projectRevision !== null) {
    // The paperclip belongs to the current project. The archive toolbar, on the other hand,
    // opens a standalone diagnostic conversation and must never send private mod sources.
    await router.replace({ name: 'ai', hash: '#workshop' })
    await nextTick(); await workshop.value?.attachCrash(id, intent.projectRevision)
    return
  }
  const thread = chats.thread(id, name)
  if (intent?.draft.trim() && !thread.draft.trim()) thread.draft = intent.draft
  await router.push({ name: 'ai', query: { chat: id } })
}
async function configured() {
  if (screen.value !== 'connection' || !resumeKey.value) return
  ready.value = true
  await nextTick(); returnButton.value?.focus()
}
function resume() { ready.value = false; void router.replace(chatLocation.value) }
function dismissReturn() {
  ready.value = false
  void router.replace({ name: 'ai', hash: '#connection', query: source.value ? { chat: source.value } : {} })
  heading.value?.focus()
}
watch(() => route.fullPath, async () => {
  if (screen.value !== 'archive') picking.value = null
  ready.value = false
  await nextTick(); heading.value?.focus({ preventScroll: true })
})
</script>

<template>
  <div class="mx-auto flex w-full max-w-[1600px] min-w-0 flex-col" :class="isChat ? 'h-full min-h-0' : 'min-h-full'">
    <header class="flex shrink-0 flex-wrap items-center gap-2 border-b border-line px-4 py-2.5 sm:px-5">
      <div class="mr-auto flex min-w-0 flex-wrap items-baseline gap-x-2"><h1 ref="heading" tabindex="-1" class="text-lg font-semibold">{{ title }}</h1>
        <span v-if="screen === 'diagnosis' && source" class="max-w-52 truncate text-sm text-muted">{{ chats.thread(source).title }}</span>
      </div>
      <nav class="flex flex-wrap items-center gap-1.5" :aria-label="t.settings.sections.ai">
        <RouterLink v-if="!isChat" :to="chatLocation" class="btn"><ArrowLeft :size="15" aria-hidden="true" />{{ labels.backToChat }}</RouterLink>
        <template v-else>
          <RouterLink v-if="screen === 'diagnosis'" :to="{ name: 'ai', hash: '#workshop' }" class="btn"><MessageSquare :size="15" aria-hidden="true" />{{ labels.modChat }}</RouterLink>
          <RouterLink :to="archiveLocation" class="btn"><Archive :size="15" aria-hidden="true" />{{ t.aiPage.crashArchive }}</RouterLink>
          <RouterLink :to="connectionLocation" class="btn" :aria-label="t.aiPage.modelSettings" :title="t.aiPage.modelSettings"><Settings :size="15" aria-hidden="true" /><span class="hidden sm:inline">{{ t.aiPage.modelSettings }}</span></RouterLink>
        </template>
      </nav>
    </header>
    <div v-if="screen === 'connection'" class="mx-auto w-full max-w-5xl p-4 sm:p-5"><AiSettings @configured="configured" /></div>
    <div v-if="screen === 'archive'" class="mx-auto w-full max-w-5xl p-4 sm:p-5"><CrashDialog @open="openCrashChat" /></div>
    <CrashChat v-if="screen === 'diagnosis' && source" :key="source" :source="source" @configure="router.push(connectionLocation)" @logs="pickLogs" />
    <JavaWorkshop v-if="visitedWorkshop" ref="workshop" v-show="screen === 'workshop'" :active="screen === 'workshop'" @configure="router.push(connectionLocation)" @logs="pickLogs" />
    <ModalDialog v-if="ready && screen === 'connection' && resumeKey" :title="returnLabel" size="sm" @close="dismissReturn">
      <p>{{ resumeKey === 'workshop' ? t.ai.saved : t.aiPage.ready }}</p>
      <template #footer><button ref="returnButton" class="btn btn-primary" @click="resume">{{ returnLabel }}</button></template>
    </ModalDialog>
  </div>
</template>
