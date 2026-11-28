<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { RouterView, useRoute, useRouter } from 'vue-router'
import { getOnboarding, getRelocationReport, noteUpdateActivity } from './api/commands'
import type { OnboardingInfo, RelocationReport } from './api/types'
import BlockedFilesDialog from './components/BlockedFilesDialog.vue'
import LaunchScanDialog from './components/LaunchScanDialog.vue'
import ModCompatDialog from './components/ModCompatDialog.vue'
import MainToolbar from './components/MainToolbar.vue'
import RelocationNotice from './components/RelocationNotice.vue'
import SizeGrip from './components/SizeGrip.vue'
import StatusBar from './components/StatusBar.vue'
import SteamNav from './components/SteamNav.vue'
import TitleBar from './components/TitleBar.vue'
import TaskBar from './components/TaskBar.vue'
import ToastHost from './components/ToastHost.vue'
import { language, t } from './i18n'
import { useCustomizationStore } from './stores/customization'
import { useChatSessionsStore } from './stores/chatSessions'
import { useInstancesStore } from './stores/instances'
import { useLayoutStore } from './stores/layout'
import { useSettingsStore } from './stores/settings'
import { useTasksStore } from './stores/tasks'
import { useUpdateStore } from './stores/update'
import OnboardingView from './views/OnboardingView.vue'
import WelcomeView from './views/WelcomeView.vue'
import SteamLibraryView from './views/SteamLibraryView.vue'

const settings = useSettingsStore()
const instances = useInstancesStore()
const tasks = useTasksStore()
const layout = useLayoutStore()
const update = useUpdateStore()
const customization = useCustomizationStore()
const route = useRoute()
const router = useRouter()
const LAST_VIEW = 'k0t1k.lastView'
const viewReady = ref(false)

function discussLatestCrash() {
  const crash = instances.crashes[instances.crashes.length - 1]
  if (!crash) return
  const source = crash.archiveId ? `archive:${crash.archiveId}` : `live:${crash.sessionId}`
  void tasks.guard(async () => {
    const session = await useChatSessionsStore().forCrash(source, instances.byId(crash.instanceId)?.name ?? crash.instanceId)
    await router.push({ name: 'ai', query: { session: session.id } })
  })
}

// Persist only the page and its in-app tab/hash, not link queries or forms.
function saveView() {
  if (!viewReady.value || !route.name) return
  try { localStorage.setItem(LAST_VIEW, route.path + route.hash) }
  catch (error) { console.warn('cannot remember the last launcher view', error) }
}
watch(() => route.fullPath, saveView)

async function restoreView() {
  try {
    if (route.fullPath === '/' && !welcome.value && instances.loaded) {
      const saved = localStorage.getItem(LAST_VIEW)
      if (saved?.startsWith('/') && !saved.startsWith('//')) {
        const target = router.resolve(saved)
        if (target.name && (target.name !== 'instance' || instances.byId(String(target.params.id)))) {
          await router.replace(target.path + target.hash)
        }
      }
    }
  } catch (error) { console.warn('cannot restore the last launcher view', error) }
  viewReady.value = true
  saveView()
}

const activityEvents = ['pointerdown', 'keydown', 'wheel', 'input', 'focus'] as const
let lastActivitySent = -Infinity
function noteActivity() {
  const now = performance.now()
  if (now - lastActivitySent < 750) return
  lastActivitySent = now
  void noteUpdateActivity().catch((error: unknown) => console.warn('cannot report launcher activity', error))
}

onBeforeUnmount(() => {
  for (const name of activityEvents) window.removeEventListener(name, noteActivity, true)
})

// `undefined` until the backend has said whether the launcher still has to ask where to live
const onboarding = ref<OnboardingInfo | null | undefined>(undefined)
const relocationReport = ref<RelocationReport | null>(null)
// Decided once after loading: adding an account or an instance during the welcome must not close it.
const welcome = ref(false)

onMounted(async () => {
  for (const name of activityEvents) window.addEventListener(name, noteActivity, { capture: true, passive: true })
  noteActivity()
  // tasks first so no progress event emitted during startup is missed
  await tasks.init()
  const pending = (await tasks.guard(getOnboarding)) ?? null
  if (pending) {
    onboarding.value = pending
    return
  }
  await tasks.guard(() => Promise.all([settings.load(), instances.init()]))
  // after the settings: theme files and the chosen cat or icon set apply on top of them
  await customization.refresh()
  const loaded = settings.settings
  welcome.value = !!loaded && !loaded.onboarding.welcomeDone && !loaded.accounts.length && !instances.instances.length
  await restoreView()
  // only now: showing the library first would flash it (and start its requests) before the welcome replaces it
  onboarding.value = null
  if (settings.settings?.updates.checkOnStartup) void update.check(true, true, true)
  const report = await tasks.guard(getRelocationReport)
  if (!report) return
  if (report.problems.length) relocationReport.value = report
  else if (report.installedTo) tasks.toast(`${t.onboarding.reportOk}: ${report.installedTo}`, 'ok')
})
</script>

<template>
  <!-- remounted on a language change, so values computed once in setup pick up the new dictionary -->
  <div :key="language" class="flex h-full flex-col">
    <TitleBar />
    <OnboardingView v-if="onboarding" :info="onboarding" />
    <WelcomeView v-else-if="onboarding === null && welcome" @done="welcome = false" />
    <template v-else-if="onboarding === null">
      <SteamNav v-if="layout.mode === 'steam'" />
      <MainToolbar v-else-if="layout.toolbar === 'top'" />
      <main class="min-h-0 flex-1 overflow-y-auto">
        <RouterView v-slot="{ Component, route }">
          <!-- the Steam-like library shows the instance pages inside itself -->
          <SteamLibraryView v-if="layout.mode === 'steam' && (route.name === 'library' || route.name === 'instance')" />
          <component :is="Component" v-else />
        </RouterView>
      </main>
      <MainToolbar v-if="layout.mode !== 'steam' && layout.toolbar === 'bottom'" />
      <TaskBar />
      <StatusBar />
    </template>
    <RelocationNotice v-if="relocationReport" :report="relocationReport" @close="relocationReport = null" />
    <BlockedFilesDialog v-if="tasks.blocked.length" :files="tasks.blocked" :instance-id="tasks.blockedInstanceId" @close="tasks.blocked = []" />
    <button v-if="onboarding === null && instances.crashes.length && route.name !== 'ai'" class="btn btn-primary fixed bottom-12 right-4 z-50 shadow-lg" @click="discussLatestCrash">{{ t.ai.reopen }}</button>
    <ModCompatDialog />
    <LaunchScanDialog />
    <ToastHost />
    <SizeGrip />
  </div>
</template>
