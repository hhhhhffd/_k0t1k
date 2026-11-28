<script setup lang="ts">
import { Archive, ArrowLeft, History, Settings } from '@lucide/vue'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import type { ChatSession, SessionData, SessionSummary } from '../api/chatSessions'
import { javaWorkshop as desk, type JavaDraft, type JavaInput } from '../api/javaWorkshop'
import AiSettings from '../components/AiSettings.vue'
import ChatSessionList from '../components/ChatSessionList.vue'
import CrashChat from '../components/CrashChat.vue'
import CrashDialog from '../components/CrashDialog.vue'
import JavaWorkshop from '../components/JavaWorkshop.vue'
import ModalDialog from '../components/ModalDialog.vue'
import { language, t } from '../i18n'
import { chatText } from '../i18n/chat'
import { crashKey, useChatSessionsStore, validSessionId } from '../stores/chatSessions'
import { useCrashChatStore } from '../stores/crashChat'
import { errorMessage } from '../utils/format'
import { workshopRequest, workshopRequestSession } from '../utils/modWorkshop'

const route = useRoute(), router = useRouter()
const sessions = useChatSessionsStore(), crashChats = useCrashChatStore()
const labels = computed(() => chatText[language.value])
const current = shallowRef<ChatSession | null>(null)
const project = shallowRef<JavaDraft | null>(null)
const workshop = ref<InstanceType<typeof JavaWorkshop>>()
const mountKey = ref(0), workshopBusy = ref(false), moving = ref(0)
const locked = computed(() => !!moving.value || workshopBusy.value)
const mobileHistory = ref(false), fault = ref(''), ready = ref(false)
const editing = ref<{ type: 'rename' | 'remove'; row: SessionSummary } | null>(null), name = ref('')
const heading = ref<HTMLElement>(), returnButton = ref<HTMLButtonElement>(), menuButton = ref<HTMLButtonElement>()
const picking = ref<{ owner: string; draft: string; revision: number | null } | null>(null)
const screen = computed(() => route.hash === '#crash' ? 'archive' : route.hash === '#connection' || (!route.hash && route.query.resume) ? 'connection' : 'chat')
const title = computed(() => screen.value === 'archive' ? t.aiPage.crashArchive : screen.value === 'connection' ? t.aiPage.modelSettings : current.value?.title || t.settings.sections.ai)
const returnLabel = computed(() => current.value?.kind === 'crash' ? t.ai.reopen : t.aiPage.toWorkshop)
const chatLocation = computed(() => ({ name: 'ai', query: current.value ? { session: current.value.id } : {} }))
const archiveLocation = computed(() => ({ ...chatLocation.value, hash: '#crash' }))
const connectionLocation = computed(() => ({ name: 'ai', hash: '#connection', query: current.value ? { session: current.value.id, resume: current.value.id } : {} }))
const saveProblem = computed(() => [...sessions.failures][0])
let alive = true, queue: Promise<void> = Promise.resolve()
// Restore and switch the single native editor in order; stale router callbacks cannot replace
// a newly opened project. None of these operations contacts the model or Minecraft catalogs.
function run(action: () => Promise<void>) {
  moving.value++
  queue = queue.then(async () => {
    if (!alive || route.name !== 'ai') return
    fault.value = ''
    try { await action() } catch (e) { if (alive) fault.value = errorMessage(e) }
  }).finally(() => { moving.value-- })
  return queue
}
async function activate(value: ChatSession, force = false) {
  if (!force && current.value?.id === value.id) return
  if (workshopBusy.value) throw new Error(labels.value.finishJob)
  const previous = current.value?.id
  if (previous) await sessions.flush(previous)
  const restored = await desk.activate(value.kind === 'workshop' ? value.id : null)
  if (!alive) return
  if (restored && restored.sessionId !== value.id) throw new Error(labels.value.missingSession)
  project.value = restored; current.value = value; mountKey.value++; workshopBusy.value = false
  sessions.remember(value.id)
  if (previous && previous !== value.id && !crashChats.busy(previous)) {
    await nextTick() // release private previews only after their composer is unmounted
    crashChats.forget(previous); sessions.release(previous)
  }
}
async function go(value: ChatSession, replace = false, reload = false) {
  await activate(value, reload)
  if (!alive) return
  mobileHistory.value = false; ready.value = false
  const location = { name: 'ai', query: { session: value.id } }
  if (replace) await router.replace(location); else await router.push(location)
}
async function sync(refresh = false) {
  const path = route.fullPath
  await sessions.list(refresh)
  if (!alive || path !== route.fullPath) return
  const desired = route.query.session
  let value: ChatSession | undefined
  if (workshopRequest.value && route.hash === '#workshop' && !workshopRequestSession.value) {
    // A migration request must never replace a different saved project.
    value = await sessions.create('workshop', null, workshopRequest.value.fileName || labels.value.newChat)
    workshopRequestSession.value = value.id
  } else if (desired != null) {
    if (!validSessionId(desired)) throw new Error(labels.value.missingSession)
    if (current.value?.id === desired && !refresh) return
    value = await sessions.load(desired)
  } else {
    const oldSource = crashKey(route.query.chat) ?? crashKey(route.query.resume)
    if (oldSource) value = await sessions.forCrash(oldSource, labels.value.crash)
    else if (workshopRequest.value && workshopRequestSession.value && route.hash === '#workshop') value = await sessions.load(workshopRequestSession.value)
    else if (current.value && (route.hash !== '#workshop' || current.value.kind === 'workshop')) value = current.value
    else {
      const lastId = sessions.remembered()
      const wantWorkshop = route.hash === '#workshop' || route.query.resume === 'workshop'
      const choices = sessions.ordered.filter(row => !wantWorkshop || row.kind === 'workshop')
      const last = choices.find(row => row.id === lastId) || choices[0]
      if (last) value = await sessions.load(last.id)
      else if (screen.value === 'chat' || route.query.resume) value = await sessions.create('workshop', null, labels.value.newChat)
    }
  }
  if (!value || !alive || path !== route.fullPath) return
  await activate(value, refresh)
  if (alive && path === route.fullPath && desired !== value.id) {
    const query = route.query.resume ? { session: value.id, resume: value.id } : { session: value.id }
    await router.replace({ name: 'ai', hash: route.query.resume ? '#connection' : route.hash, query })
  }
}
watch(() => route.fullPath, path => {
  if (route.name !== 'ai') return
  ready.value = false
  if (screen.value !== 'archive') picking.value = null
  if (current.value && route.query.session === current.value.id && !(workshopRequest.value && !workshopRequestSession.value)) return
  void run(async () => { if (route.fullPath === path) await sync() })
}, { immediate: true })
function choose(id: string) { if (!locked.value) void run(async () => go(await sessions.load(id), false, id === current.value?.id)) }
function createChat() {
  if (!locked.value) void run(async () => {
    if (current.value) await sessions.flush(current.value.id)
    await go(await sessions.create('workshop', null, labels.value.newChat))
    await nextTick(); heading.value?.focus({ preventScroll: true })
  })
}
function newProject(input: JavaInput, target: SessionData['target']) {
  if (!locked.value) void run(async () => {
    if (current.value) await sessions.flush(current.value.id)
    const session = await sessions.create('workshop', null, labels.value.newChat)
    if (target) { sessions.patch(session.id, { target }); await sessions.flush(session.id) }
    await go(session); await nextTick(); await workshop.value?.openInput(input)
  })
}
function freshCrash(row: SessionSummary) {
  if (!locked.value && row.source) void run(async () => {
    const from = await sessions.load(row.id)
    if (!from.sourceAvailable) throw new Error(labels.value.pastLive)
    await go(await sessions.create('crash', row.source, labels.value.crash))
  })
}
function edit(type: 'rename' | 'remove', row: SessionSummary) {
  if (locked.value) return
  mobileHistory.value = false; editing.value = { type, row }; name.value = row.title
}
function confirmEdit() {
  const op = editing.value
  if (!op || locked.value) return
  void run(async () => {
    if (op.type === 'rename') await sessions.rename(op.row.id, name.value)
    else {
      if (crashChats.busy(op.row.id)) throw new Error(labels.value.finishJob)
      if (current.value?.id === op.row.id) {
        const next = sessions.ordered.find(s => s.id !== op.row.id)
        await go(next ? await sessions.load(next.id) : await sessions.create('workshop', null, labels.value.newChat), true)
      }
      await sessions.remove(op.row.id); crashChats.forget(op.row.id)
    }
  }); editing.value = null
}
function pickLogs(draft: string, revision: number | null = null) {
  if (!current.value || locked.value) return
  picking.value = { owner: current.value.id, draft, revision }
  void router.push(archiveLocation.value)
}
function openCrashChat(key: string, label: string) {
  const source = crashKey(key)
  if (!source || locked.value) return
  const intent = picking.value; picking.value = null
  void run(async () => {
    if (intent && intent.revision !== null && current.value?.id === intent.owner && current.value.kind === 'workshop') {
      await router.replace(chatLocation.value); await nextTick(); await workshop.value?.attachCrash(source, intent.revision)
      return
    }
    const session = current.value?.source === source && current.value.sourceAvailable ? current.value : await sessions.forCrash(source, label)
    if (intent?.draft.trim() && !session.data.draft.trim()) { sessions.patch(session.id, { draft: intent.draft }); await sessions.flush(session.id) }
    await go(session)
  })
}
async function configured() {
  if (screen.value !== 'connection' || !route.query.resume || !current.value) return
  ready.value = true; await nextTick(); returnButton.value?.focus()
}
function resume() { ready.value = false; void router.replace(chatLocation.value) }
function dismissReturn() { ready.value = false; void router.replace({ ...chatLocation.value, hash: '#connection' }) }
function flushCurrent() { if (current.value) void sessions.flush(current.value.id).catch(() => { /* saveProblem is visible, data remains in memory */ }) }
function retrySave(id: string) { void run(() => sessions.flush(id)) }
function onFocusOut(e: FocusEvent) { if (e.target instanceof HTMLTextAreaElement) flushCurrent() }
onMounted(() => { window.addEventListener('pagehide', flushCurrent) })
onBeforeUnmount(() => { alive = false; window.removeEventListener('pagehide', flushCurrent); flushCurrent() })
</script>

<template>
  <div class="mx-auto flex h-full w-full max-w-[1680px] min-h-0 min-w-0">
    <aside class="hidden w-56 shrink-0 flex-col border-r border-line bg-surface md:flex xl:w-64">
      <ChatSessionList :sessions="sessions.ordered" :active="current?.id ?? null" :locked="locked" @open="choose" @create="createChat" @rename="row => edit('rename', row)" @remove="row => edit('remove', row)" @fresh-crash="freshCrash" />
    </aside>
    <div class="flex min-h-0 min-w-0 flex-1 flex-col" @focusout="onFocusOut">
      <header class="flex shrink-0 flex-wrap items-center gap-2 border-b border-line px-3 py-2 sm:px-4">
        <span class="md:hidden"><button ref="menuButton" type="button" class="btn" :aria-label="labels.history" @click="mobileHistory = true"><History :size="16" />{{ labels.history }}</button></span>
        <div class="mr-auto flex min-w-0 max-w-full items-baseline gap-2"><h1 ref="heading" tabindex="-1" class="truncate text-[15px] font-semibold text-fg sm:text-lg" :title="title">{{ title }}</h1><span v-if="current && sessions.dirty.has(current.id) && !sessions.failures.has(current.id)" class="text-[11px] text-muted">{{ labels.saving }}</span></div>
        <nav class="flex items-center gap-1.5" :aria-label="t.settings.sections.ai">
          <RouterLink v-if="screen !== 'chat'" :to="chatLocation" class="btn"><ArrowLeft :size="15" />{{ labels.backToChat }}</RouterLink>
          <template v-else>
            <RouterLink :to="archiveLocation" class="btn" :aria-label="t.aiPage.crashArchive" :title="t.aiPage.crashArchive"><Archive :size="15" /><span class="hidden sm:inline">{{ t.aiPage.crashArchive }}</span></RouterLink>
            <RouterLink :to="connectionLocation" class="btn" :aria-label="t.aiPage.modelSettings" :title="t.aiPage.modelSettings"><Settings :size="15" /><span class="hidden lg:inline">{{ t.aiPage.modelSettings }}</span></RouterLink>
          </template>
        </nav>
      </header>
      <div v-if="fault" role="alert" class="flex flex-wrap items-center gap-2 px-4 py-2 text-sm text-danger"><span class="break-words">{{ fault }}</span><button class="btn" :disabled="locked" @click="run(() => sync(true))">{{ labels.retry }}</button></div>
      <div v-if="saveProblem" role="alert" class="flex flex-wrap items-center gap-2 px-4 py-2 text-sm text-danger"><span>{{ labels.saveFailed }}: {{ sessions.record(saveProblem[0]).title }} · {{ saveProblem[1] }}</span><button class="btn" @click="retrySave(saveProblem[0])">{{ labels.retrySave }}</button></div>
      <details v-if="sessions.listWarnings.length" class="px-4 py-1 text-xs text-warn"><summary>{{ labels.listWarning }}</summary><p v-for="issue in sessions.listWarnings" :key="issue" class="break-words">{{ issue }}</p></details>
      <div v-if="screen === 'connection'" class="min-h-0 overflow-y-auto"><div class="mx-auto w-full max-w-5xl p-4"><AiSettings @configured="configured" /></div></div>
      <div v-if="screen === 'archive'" class="min-h-0 overflow-y-auto"><div class="mx-auto w-full max-w-5xl p-4"><CrashDialog @open="openCrashChat" /></div></div>
      <p v-if="!current && moving && screen === 'chat'" role="status" class="m-auto text-sm text-muted">{{ labels.loadingSession }}</p>
      <div v-if="current" v-show="screen === 'chat'" class="flex min-h-0 min-w-0 flex-1 flex-col" :inert="!!moving">
        <CrashChat v-if="current.kind === 'crash' && screen === 'chat'" :key="current.id" :session-id="current.id" @configure="router.push(connectionLocation)" @logs="pickLogs" />
        <JavaWorkshop v-if="current.kind === 'workshop'" ref="workshop" :key="`${current.id}:${mountKey}`" :session-id="current.id" :initial-project="project" :active="screen === 'chat' && !moving" @busy="v => workshopBusy = v" @new-session="createChat" @new-project="newProject" @reopen="choose(current.id)" @configure="router.push(connectionLocation)" @logs="pickLogs" />
      </div>
    </div>
    <ModalDialog v-if="mobileHistory" :title="labels.history" size="sm" @close="mobileHistory = false; menuButton?.focus()">
      <ChatSessionList compact :sessions="sessions.ordered" :active="current?.id ?? null" :locked="locked" @open="choose" @create="createChat" @rename="row => edit('rename', row)" @remove="row => edit('remove', row)" @fresh-crash="freshCrash" />
    </ModalDialog>
    <ModalDialog v-if="editing" :title="editing.type === 'rename' ? labels.rename : labels.deleteChat" size="sm" @close="editing = null">
      <form v-if="editing.type === 'rename'" id="session-name-form" @submit.prevent="confirmEdit"><label class="flex flex-col gap-2">{{ labels.name }}<input v-model="name" class="input" maxlength="72" autofocus /></label></form>
      <template v-else><p class="mb-2 break-words font-semibold">{{ editing.row.title }}</p><p class="text-muted">{{ labels.deleteWarning }}</p></template>
      <template #footer><button class="btn" @click="editing = null">{{ t.common.cancel }}</button><button v-if="editing.type === 'rename'" class="btn btn-primary" form="session-name-form" :disabled="!name.trim()">{{ t.common.save }}</button><button v-else class="btn btn-danger" @click="confirmEdit">{{ labels.deleteChat }}</button></template>
    </ModalDialog>
    <ModalDialog v-if="ready && screen === 'connection'" :title="returnLabel" size="sm" @close="dismissReturn">
      <p>{{ current?.kind === 'crash' ? t.aiPage.ready : t.ai.saved }}</p><template #footer><button ref="returnButton" class="btn btn-primary" @click="resume">{{ returnLabel }}</button></template>
    </ModalDialog>
  </div>
</template>
