<script setup lang="ts">
import { Upload } from '@lucide/vue'
import { computed, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import type { GameCrashed, SessionId } from '../api/types'
import { language, t } from '../i18n'
import { chatText } from '../i18n/chat'
import { useInstancesStore } from '../stores/instances'
import { openExternal } from '../utils/external'
import { uploadSessionLog } from '../utils/uploadLog'
import CrashArchive from './CrashArchive.vue'
import { crashArchiveStrings } from './crashArchiveStrings'

const emit = defineEmits<{ open: [source: string, title: string] }>()
const archiveView = ref<InstanceType<typeof CrashArchive> | null>(null)
const store = useInstancesStore()
const router = useRouter()
const archivedIds = ref<string[]>([])
const liveCrashes = computed(() => store.crashes.filter(crash => !crash.archiveId || !archivedIds.value.includes(crash.archiveId)))
watch(() => store.crashes.map(crash => crash.archiveId).filter(Boolean).join('\n'), () => { void archiveView.value?.refresh() })

const uploading = ref(new Set<SessionId>())
const links = ref(new Map<SessionId, string>())
const nameOf = (crash: GameCrashed) => store.byId(crash.instanceId)?.name ?? crash.instanceId
const sessionOf = (crash: GameCrashed) => store.sessionsOf(crash.instanceId).find(s => s.sessionId === crash.sessionId)

async function upload(crash: GameCrashed) {
  uploading.value = new Set(uploading.value).add(crash.sessionId)
  try {
    const link = await uploadSessionLog(crash.sessionId)
    if (link) links.value = new Map(links.value).set(crash.sessionId, link)
  } finally { uploading.value = new Set([...uploading.value].filter(id => id !== crash.sessionId)) }
}
function showLogs(crash: GameCrashed) {
  void router.push({ name: 'instance', params: { id: crash.instanceId }, query: { tab: 'logs' } })
}
</script>

<template>
  <section class="flex min-w-0 flex-col gap-4" :aria-label="t.aiPage.diagnostics">
    <CrashArchive ref="archiveView" @open="(source, title) => emit('open', source, title)" @listed="archivedIds = $event" />
    <h3 v-if="liveCrashes.length" class="font-semibold">{{ crashArchiveStrings[language].live }}</h3>
    <ul v-if="liveCrashes.length" class="flex flex-col gap-2">
      <li v-for="crash in [...liveCrashes].reverse()" :key="crash.sessionId" class="flex min-w-0 flex-col rounded-lg border border-line bg-raised">
        <button type="button" class="min-w-0 rounded-lg px-3 py-2 text-left hover:bg-base focus-visible:outline focus-visible:outline-accent" :aria-label="`${chatText[language].openCrash}: ${nameOf(crash)}`" @click="emit('open', crash.archiveId ? `archive:${crash.archiveId}` : `live:${crash.sessionId}`, nameOf(crash))">
          <span class="block break-words font-semibold">{{ nameOf(crash) }}<template v-if="sessionOf(crash)"> · {{ t.instance.session(sessionOf(crash)!.number) }}</template></span>
          <span class="block text-xs text-muted"><template v-if="sessionOf(crash)">{{ new Date(sessionOf(crash)!.startedAt).toLocaleString(language) }} · </template>{{ t.crash.exitCode(crash.exitCode) }}</span>
          <span class="block text-xs text-muted">{{ crash.crashReport ? chatText[language].report : chatText[language].noReport }}</span>
        </button>
        <div class="flex flex-wrap gap-1.5 px-3 pb-2">
          <button type="button" class="btn h-7 text-xs" :disabled="uploading.has(crash.sessionId)" @click="upload(crash)"><Upload :size="13" />{{ uploading.has(crash.sessionId) ? t.instance.uploading : t.instance.uploadLog }}</button>
          <button type="button" class="btn h-7 text-xs" @click="showLogs(crash)">{{ chatText[language].gameLogs }}</button>
          <a v-if="links.get(crash.sessionId)" :href="links.get(crash.sessionId)" class="selectable min-w-0 break-all text-xs text-accent underline" :title="t.instance.uploadedLink" @click.prevent="openExternal(links.get(crash.sessionId)!)">{{ links.get(crash.sessionId) }}</a>
        </div>
      </li>
    </ul>
  </section>
</template>
