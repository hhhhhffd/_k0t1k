<script setup lang="ts">
import { ExternalLink, Upload } from '@lucide/vue'
import { computed, nextTick, ref, watch } from 'vue'
import AiAnswer from './AiAnswer.vue'
import CrashArchive from './CrashArchive.vue'
import { crashArchiveStrings } from './crashArchiveStrings'
import { useRouter } from 'vue-router'
import * as api from '../api/commands'
import type { AiCrashPreview, GameCrashed, SessionId } from '../api/types'
import { language, t } from '../i18n'
import { useInstancesStore } from '../stores/instances'
import { useTasksStore } from '../stores/tasks'
import { openExternal } from '../utils/external'
import { uploadSessionLog } from '../utils/uploadLog'

const emit = defineEmits<{ configure: [id: string] }>()
const section = ref<HTMLElement | null>(null)
const archiveView = ref<InstanceType<typeof CrashArchive> | null>(null)
const store = useInstancesStore()
const tasks = useTasksStore()
const router = useRouter()
const archivedIds = ref<string[]>([])
const liveCrashes = computed(() => store.crashes.filter(crash => !crash.archiveId || !archivedIds.value.includes(crash.archiveId)))
watch(() => store.crashes.map(crash => crash.archiveId).filter(Boolean).join('\n'), () => { void archiveView.value?.refresh() })

const uploading = ref(new Set<SessionId>())
const links = ref(new Map<SessionId, string>())
type Analysis = { busy: boolean; unconfigured: boolean; preview: AiCrashPreview | null; answer: string; error: string }
const analyses = ref<Record<string, Analysis>>({})
function state(id: SessionId): Analysis {
  if (!analyses.value[id]) analyses.value[id] = { busy: false, unconfigured: false, preview: null, answer: '', error: '' }
  return analyses.value[id]!
}
async function prepare(crash: GameCrashed) {
  const item = state(crash.sessionId)
  item.busy = true; item.error = ''; item.unconfigured = false; item.preview = null; item.answer = ''
  try {
    const settings = await api.getAiSettings()
    if (!settings.configured) item.unconfigured = true
    else item.preview = await api.prepareAiCrash(crash.sessionId)
  } catch (e) { item.error = String(e) } finally { item.busy = false }
}
async function send(crash: GameCrashed) {
  const item = state(crash.sessionId)
  if (!item.preview || item.busy) return
  item.busy = true; item.error = ''
  try { item.answer = await api.analyzeAiCrash(crash.sessionId, item.preview, language.value) }
  catch (e) { item.error = String(e) } finally { item.busy = false }
}
async function resume(key: string) {
  if (key.startsWith('archive:')) {
    await archiveView.value?.resume(key.slice('archive:'.length))
    return
  }
  if (!key.startsWith('live:')) return
  const id = Number(key.slice('live:'.length))
  const crash = store.crashes.find(item => item.sessionId === id)
  if (!crash) return
  await nextTick()
  const card = section.value?.querySelector<HTMLElement>(`[data-session-id="${id}"]`)
  card?.scrollIntoView({ block: 'center' })
  card?.focus({ preventScroll: true })
  await prepare(crash)
}
defineExpose({ resume })

const nameOf = (crash: GameCrashed) => store.byId(crash.instanceId)?.name ?? crash.instanceId
const numberOf = (crash: GameCrashed) => store.sessionsOf(crash.instanceId).find((s) => s.sessionId === crash.sessionId)?.number

async function upload(crash: GameCrashed) {
  uploading.value = new Set(uploading.value).add(crash.sessionId)
  const link = await uploadSessionLog(crash.sessionId)
  uploading.value = new Set([...uploading.value].filter((id) => id !== crash.sessionId))
  if (link) links.value = new Map(links.value).set(crash.sessionId, link)
}

function openReport(crash: GameCrashed) {
  void tasks.guard(() => api.openCrashReport(crash.sessionId))
}

function showLogs(crash: GameCrashed) {
  const instanceId = crash.instanceId
  void router.push({ name: 'instance', params: { id: instanceId }, query: { tab: 'logs' } })
}
</script>

<template>
  <section ref="section" class="flex flex-col gap-4" :aria-label="t.crash.title">
    <h2 class="text-lg font-semibold">{{ t.crash.title }}</h2>
    <CrashArchive ref="archiveView" @configure="emit('configure', $event)" @listed="archivedIds = $event">
      <template #actions="{ id }">
        <template v-for="crash in store.crashes.filter(item => item.archiveId === id)" :key="crash.sessionId">
          <a v-if="links.get(crash.sessionId)" :href="links.get(crash.sessionId)" class="selectable block break-all text-[12px] text-accent underline" :title="t.instance.uploadedLink" @click.prevent="openExternal(links.get(crash.sessionId)!)">{{ links.get(crash.sessionId) }}</a>
          <div class="mt-2 flex flex-wrap gap-1.5">
            <button v-if="crash.crashReport" class="btn h-7 text-[12px]" @click="openReport(crash)"><ExternalLink :size="13" />{{ t.crash.openReport }}</button>
            <button class="btn h-7 text-[12px]" :disabled="uploading.has(crash.sessionId)" @click="upload(crash)"><Upload :size="13" />{{ uploading.has(crash.sessionId) ? t.instance.uploading : t.instance.uploadLog }}</button>
            <button class="btn h-7 text-[12px]" @click="showLogs(crash)">{{ t.crash.logs }}</button>
          </div>
        </template>
      </template>
    </CrashArchive>
    <h3 v-if="liveCrashes.length" class="font-semibold">{{ crashArchiveStrings[language].live }}</h3>
    <ul v-if="liveCrashes.length" class="flex flex-col gap-3">
      <li v-for="crash in [...liveCrashes].reverse()" :key="crash.sessionId" :data-session-id="crash.sessionId" tabindex="-1" class="flex min-w-0 flex-col gap-1.5 rounded-lg border border-line bg-raised px-3 py-2.5">
        <div class="flex items-center gap-2">
          <span class="min-w-0 flex-1 truncate font-semibold">{{ nameOf(crash) }}<template v-if="numberOf(crash) !== undefined"> · {{ t.instance.session(numberOf(crash)!) }}</template></span>
          <span class="text-[12px] text-muted">{{ t.crash.exitCode(crash.exitCode) }}</span>
        </div>
        <p v-if="crash.crashReport" class="selectable break-all font-mono text-[12px] text-faint">{{ crash.crashReport }}</p>
        <p v-else class="text-[12px] text-faint">{{ t.crash.noReport }}</p>
        <a
          v-if="links.get(crash.sessionId)"
          :href="links.get(crash.sessionId)"
          class="selectable text-[12px] text-accent underline"
          :title="t.instance.uploadedLink"
          @click.prevent="openExternal(links.get(crash.sessionId)!)"
        >{{ links.get(crash.sessionId) }}</a>
        <div class="flex flex-wrap gap-1.5">
          <button v-if="crash.crashReport" class="btn h-7 text-[12px]" @click="openReport(crash)"><ExternalLink :size="13" />{{ t.crash.openReport }}</button>
          <button class="btn h-7 text-[12px]" :disabled="uploading.has(crash.sessionId)" @click="upload(crash)">
            <Upload :size="13" />{{ uploading.has(crash.sessionId) ? t.instance.uploading : t.instance.uploadLog }}
          </button>
          <button class="btn h-7 text-[12px]" @click="showLogs(crash)">{{ t.crash.logs }}</button>
          <button class="btn h-7 text-[12px]" :disabled="state(crash.sessionId).busy" @click="prepare(crash)">{{ state(crash.sessionId).busy && !state(crash.sessionId).preview ? t.ai.preparing : t.ai.analyze }}</button>
        </div>
        <div v-if="state(crash.sessionId).unconfigured" class="flex flex-wrap items-center gap-2 text-[12px] text-muted">
          <span>{{ t.ai.notConfigured }}</span><button class="btn h-7" @click="emit('configure', `live:${crash.sessionId}`)">{{ t.ai.configure }}</button>
        </div>
        <template v-if="state(crash.sessionId).preview">
          <details class="min-w-0 text-[12px]" open>
            <summary class="cursor-pointer font-medium">{{ t.ai.preview }}</summary>
            <p class="my-2 break-all text-muted">{{ t.ai.destination }} ({{ state(crash.sessionId).preview!.local ? t.ai.local : t.ai.remote }}): {{ state(crash.sessionId).preview!.destination }}</p>
            <p class="mb-2 break-all text-muted">{{ t.ai.model }}: {{ state(crash.sessionId).preview!.model }}</p>
            <pre class="selectable max-h-48 overflow-auto whitespace-pre-wrap break-all rounded bg-base p-2">{{ state(crash.sessionId).preview!.text }}</pre>
          </details>
          <button class="btn h-7 w-fit text-[12px]" :disabled="state(crash.sessionId).busy" @click="send(crash)">{{ state(crash.sessionId).busy ? t.ai.sending : state(crash.sessionId).error ? t.ai.retry : t.ai.send }}</button>
          <AiAnswer v-if="state(crash.sessionId).answer" :source="state(crash.sessionId).answer" />
        </template>
        <p v-if="state(crash.sessionId).error" role="alert" class="break-words text-[12px] text-danger">{{ t.ai.error }}: {{ state(crash.sessionId).error }}</p>
      </li>
    </ul>
  </section>
</template>
