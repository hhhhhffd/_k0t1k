<script setup lang="ts">
import { Cable, FileClock, Hammer } from '@lucide/vue'
import { computed, nextTick, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import AiSettings from '../components/AiSettings.vue'
import CrashDialog from '../components/CrashDialog.vue'
import ModalDialog from '../components/ModalDialog.vue'
import ModWorkshop from '../components/ModWorkshop.vue'
import JavaWorkshop from '../components/JavaWorkshop.vue'
import { isTauri } from '../api/commands'
import { language, t } from '../i18n'

const route = useRoute()
const router = useRouter()
const section = computed(() => route.hash === '#crash' ? 'crash' : route.hash === '#workshop' ? 'workshop' : 'settings')
const visitedWorkshop = ref(false)
watch(section, active => { if (active === 'workshop') visitedWorkshop.value = true }, { immediate: true })
const pending = computed(() => typeof route.query.resume === 'string' ? route.query.resume : null)
const crashView = ref<InstanceType<typeof CrashDialog> | null>(null)
const ready = ref(false)
const workshopTitle = computed(() => language.value === 'ru' ? 'Мастерская модов' : 'Mod workshop')
const tabs = computed(() => [
  { key: 'crash', hash: '#crash', icon: FileClock, title: language.value === 'ru' ? 'Архив вылетов' : 'Crash archive' },
  { key: 'workshop', hash: '#workshop', icon: Hammer, title: workshopTitle.value },
  { key: 'settings', hash: '', icon: Cable, title: t.aiSetup.connection },
])
function configure(id: string) { void router.push({ name: 'ai', query: { resume: id } }) }
async function resume() {
  const id = pending.value
  ready.value = false
  await router.replace({ name: 'ai', hash: id === 'workshop' ? '#workshop' : '#crash' })
  await nextTick()
  if (id && id !== 'workshop') await crashView.value?.resume(id)
}
function dismissReturn() {
  ready.value = false
  void router.replace({ name: 'ai' })
}
</script>

<template>
  <div class="mx-auto flex w-full max-w-5xl flex-col gap-5 p-4 sm:p-6">
    <header class="flex flex-wrap items-center justify-between gap-3 border-b border-line pb-3">
      <h1 class="text-xl font-bold">{{ t.settings.sections.ai }}</h1>
      <nav class="flex flex-wrap gap-1" :aria-label="t.settings.sections.ai">
        <RouterLink v-for="tab in tabs" :key="tab.key" :to="{ name: 'ai', hash: tab.hash }" class="btn" :class="section === tab.key ? 'bg-raised text-accent' : 'btn-ghost'" :aria-current="section === tab.key ? 'page' : undefined">
          <component :is="tab.icon" :size="16" />{{ tab.title }}
        </RouterLink>
      </nav>
    </header>
    <AiSettings v-if="section === 'settings'" @configured="ready = !!pending" />
    <CrashDialog v-if="section === 'crash'" ref="crashView" @configure="configure" />
    <div v-if="visitedWorkshop" v-show="section === 'workshop'" class="flex flex-col gap-4">
      <h2 class="text-lg font-semibold">{{ workshopTitle }}</h2>
      <JavaWorkshop :active="section === 'workshop'" @configure="configure('workshop')" />
      <ModWorkshop v-if="isTauri" />
    </div>
    <ModalDialog v-if="ready" :title="pending === 'workshop' ? workshopTitle : t.ai.reopen" size="sm" @close="dismissReturn">
      <p>{{ pending === 'workshop' ? t.ai.saved : t.aiPage.ready }}</p>
      <template #footer><button class="btn btn-primary" @click="resume">{{ pending === 'workshop' ? workshopTitle : t.ai.reopen }}</button></template>
    </ModalDialog>
  </div>
</template>
