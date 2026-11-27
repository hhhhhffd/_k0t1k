<script setup lang="ts">
import { ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import AiSettings from '../components/AiSettings.vue'
import CrashDialog from '../components/CrashDialog.vue'
import ModalDialog from '../components/ModalDialog.vue'
import { t } from '../i18n'
import { useInstancesStore } from '../stores/instances'

const route = useRoute()
const router = useRouter()
const instances = useInstancesStore()
const section = ref(route.hash === '#crash' ? 'crash' : 'settings')
const returning = ref(false)
const ready = ref(false)
watch(() => route.hash, hash => { section.value = hash === '#crash' ? 'crash' : 'settings' })
function show(sectionName: 'crash' | 'settings') {
  section.value = sectionName
  void router.replace({ name: 'ai', hash: sectionName === 'crash' ? '#crash' : '' })
}
function configure() { returning.value = true; show('settings') }
function configured() { if (returning.value && instances.crashes.length) { returning.value = false; ready.value = true } }
function returnToCrash() { ready.value = false; show('crash') }
</script>

<template>
  <div class="mx-auto flex w-full max-w-5xl flex-col gap-5 p-5">
    <h1 class="text-xl font-bold">{{ t.settings.sections.ai }}</h1>
    <nav class="flex flex-wrap gap-2" :aria-label="t.settings.sections.ai">
      <button class="btn" :class="section === 'settings' && 'btn-primary'" :aria-current="section === 'settings' ? 'page' : undefined" @click="show('settings')">{{ t.aiSetup.connection }}</button>
      <button class="btn" :class="section === 'crash' && 'btn-primary'" :aria-current="section === 'crash' ? 'page' : undefined" @click="show('crash')">{{ t.aiPage.diagnostics }}</button>
    </nav>
    <AiSettings v-show="section === 'settings'" @configured="configured" />
    <CrashDialog v-show="section === 'crash'" @configure="configure" />
    <ModalDialog v-if="ready" :title="t.ai.reopen" size="sm" @close="ready = false">
      <p>{{ t.aiPage.ready }}</p>
      <template #footer><button class="btn btn-primary" @click="returnToCrash">{{ t.ai.reopen }}</button></template>
    </ModalDialog>
  </div>
</template>
