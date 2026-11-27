<script setup lang="ts">
import { ArrowLeft } from '@lucide/vue'
import { computed, nextTick, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import AiHub from '../components/AiHub.vue'
import AiSettings from '../components/AiSettings.vue'
import CrashDialog from '../components/CrashDialog.vue'
import JavaWorkshop from '../components/JavaWorkshop.vue'
import ModalDialog from '../components/ModalDialog.vue'
import { language, t } from '../i18n'
import { javaWorkshopText } from '../i18n/javaWorkshop'
import { openProjectName } from '../utils/modWorkshop'

const route = useRoute()
const router = useRouter()
const root = ref<HTMLElement>()
const heading = ref<HTMLElement>()
const crashView = ref<InstanceType<typeof CrashDialog>>()
const returnButton = ref<HTMLButtonElement>()
const ready = ref(false)

const pending = computed(() => {
  const id = route.query.resume
  return typeof id === 'string' && (id === 'workshop' || /^(?:archive:[\w-]+|live:\d+)$/.test(id)) ? id : null
})
const screen = computed(() => {
  switch (route.hash) {
    case '#crash': return 'crash'
    case '#create': return 'create'
    case '#port': return 'port'
    case '#workshop': return 'workshop'
    case '#connection': return 'connection'
    default: return !route.hash && pending.value ? 'connection' : 'home'
  }
})
const inWorkshop = computed(() => screen.value === 'create' || screen.value === 'port' || screen.value === 'workshop')
const entryMode = computed(() => screen.value === 'create' ? 'new' : screen.value === 'port' ? 'port' : undefined)
const visitedWorkshop = ref(false)
const visitedCrash = ref(false)
// Keep drafts on trips to model setup. The home screen itself must not load sources, archives or provider model lists.
watch(screen, current => {
  if (inWorkshop.value) visitedWorkshop.value = true
  if (current === 'crash') visitedCrash.value = true
}, { immediate: true })
const title = computed(() => {
  if (inWorkshop.value) return javaWorkshopText[language.value].title
  if (screen.value === 'crash') return t.aiPage.diagnostics
  if (screen.value === 'connection') return t.aiPage.modelSettings
  return t.settings.sections.ai
})
const returnLabel = computed(() => pending.value === 'workshop' ? t.aiPage.toWorkshop : t.ai.reopen)

function configure(id: string) {
  void router.push({ name: 'ai', hash: '#connection', query: { resume: id } })
}
async function configured() {
  if (screen.value !== 'connection' || !pending.value) return
  ready.value = true
  await nextTick()
  returnButton.value?.focus()
}
async function resume() {
  const id = pending.value
  ready.value = false
  if (!id) return
  await router.replace({ name: 'ai', hash: id === 'workshop' ? '#workshop' : '#crash' })
  if (id !== 'workshop') {
    await nextTick()
    await crashView.value?.resume(id)
  }
}
function dismissReturn() {
  ready.value = false
  void router.replace({ name: 'ai', hash: '#connection' })
  heading.value?.focus()
}
watch(screen, async (current, previous) => {
  ready.value = false
  await nextTick()
  if (screen.value !== current) return
  const previousTile = current === 'home' && root.value?.querySelector<HTMLElement>(`[data-ai-entry="${previous}"]`)
  if (previousTile) previousTile.focus()
  else heading.value?.focus()
}, { flush: 'post' })
</script>

<template>
  <div ref="root" class="ai-page mx-auto flex w-full min-w-0 flex-col" :class="{ 'ai-page-home': screen === 'home' }">
    <header class="ai-page-heading">
      <RouterLink v-if="screen !== 'home'" :to="{ name: 'ai' }" class="ai-up"><ArrowLeft :size="15" aria-hidden="true" />{{ t.aiPage.allTools }}</RouterLink>
      <h1 ref="heading" tabindex="-1">{{ title }}</h1>
    </header>
    <AiHub v-if="screen === 'home'" :project-name="openProjectName ?? undefined" />
    <AiSettings v-if="screen === 'connection'" @configured="configured" />
    <CrashDialog v-if="visitedCrash" v-show="screen === 'crash'" ref="crashView" @configure="configure" />
    <JavaWorkshop v-if="visitedWorkshop" v-show="inWorkshop" :active="inWorkshop" :entry-mode="entryMode" @project-change="openProjectName = $event" @configure="configure('workshop')" />
    <ModalDialog v-if="ready && screen === 'connection' && pending" :title="returnLabel" size="sm" @close="dismissReturn">
      <p>{{ pending === 'workshop' ? t.ai.saved : t.aiPage.ready }}</p>
      <template #footer><button ref="returnButton" class="btn btn-primary" @click="resume">{{ returnLabel }}</button></template>
    </ModalDialog>
  </div>
</template>

<style scoped>
.ai-page { max-width: 68rem; padding: clamp(1rem, 3vw, 2.25rem); gap: 1.25rem; }
.ai-page-heading { display: grid; gap: .65rem; justify-items: start; }
.ai-page h1 { color: var(--c-fg); font-size: clamp(1.4rem, 2.3vw, 1.85rem); font-weight: 700; line-height: 1.16; letter-spacing: -.03em; }
.ai-page-home h1 { font-size: clamp(1.65rem, 3vw, 2.15rem); }
.ai-up { display: inline-flex; align-items: center; gap: .4rem; min-height: 2rem; border-radius: .3rem; color: var(--c-muted); text-decoration: none; }
.ai-up:hover { color: var(--c-fg); text-decoration: underline; }
</style>
