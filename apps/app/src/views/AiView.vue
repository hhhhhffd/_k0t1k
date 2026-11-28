<script setup lang="ts">
import { Archive, ArrowLeft, Settings } from '@lucide/vue'
import { computed, nextTick, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import AiSettings from '../components/AiSettings.vue'
import CrashDialog from '../components/CrashDialog.vue'
import JavaWorkshop from '../components/JavaWorkshop.vue'
import ModalDialog from '../components/ModalDialog.vue'
import { t } from '../i18n'

const route = useRoute()
const router = useRouter()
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
    default: return !route.hash && pending.value ? 'connection' : 'workshop'
  }
})
const inWorkshop = computed(() => screen.value === 'create' || screen.value === 'port' || screen.value === 'workshop')
const visitedWorkshop = ref(false)
const visitedCrash = ref(false)
// Keep drafts mounted while the user visits diagnostics or model setup.
watch(screen, current => {
  if (inWorkshop.value) visitedWorkshop.value = true
  if (current === 'crash') visitedCrash.value = true
}, { immediate: true })
const title = computed(() => {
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
watch(screen, async current => {
  ready.value = false
  await nextTick()
  if (screen.value === current) heading.value?.focus()
}, { flush: 'post' })
</script>

<template>
  <div class="mx-auto flex w-full max-w-[1600px] min-w-0 flex-col gap-4 p-5">
    <header class="flex flex-wrap items-center gap-2">
      <h1 ref="heading" tabindex="-1" class="mr-auto text-xl font-bold">{{ title }}</h1>
      <nav class="flex flex-wrap gap-2" :aria-label="t.settings.sections.ai">
        <RouterLink v-if="!inWorkshop" :to="{ name: 'ai' }" class="btn"><ArrowLeft :size="15" aria-hidden="true" />{{ t.aiPage.toDialog }}</RouterLink>
        <template v-else>
          <RouterLink :to="{ name: 'ai', hash: '#crash' }" class="btn"><Archive :size="15" aria-hidden="true" />{{ t.aiPage.crashArchive }}</RouterLink>
          <RouterLink :to="{ name: 'ai', hash: '#connection' }" class="btn"><Settings :size="15" aria-hidden="true" />{{ t.aiPage.modelSettings }}</RouterLink>
        </template>
      </nav>
    </header>
    <AiSettings v-if="screen === 'connection'" @configured="configured" />
    <CrashDialog v-if="visitedCrash" v-show="screen === 'crash'" ref="crashView" @configure="configure" />
    <JavaWorkshop v-if="visitedWorkshop" v-show="inWorkshop" :active="inWorkshop" @configure="configure('workshop')" />
    <ModalDialog v-if="ready && screen === 'connection' && pending" :title="returnLabel" size="sm" @close="dismissReturn">
      <p>{{ pending === 'workshop' ? t.ai.saved : t.aiPage.ready }}</p>
      <template #footer><button ref="returnButton" class="btn btn-primary" @click="resume">{{ returnLabel }}</button></template>
    </ModalDialog>
  </div>
</template>
