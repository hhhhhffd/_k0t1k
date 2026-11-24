<script setup lang="ts">
import { ExternalLink, FolderOpen, Film, RefreshCw, X } from '@lucide/vue'
import { computed, onMounted, ref } from 'vue'
import * as api from '../api/commands'
import type { MediaItem } from '../api/types'
import { t } from '../i18n'
import { useInstancesStore } from '../stores/instances'
import { useTasksStore } from '../stores/tasks'

const instances = useInstancesStore()
const tasks = useTasksStore()
const items = ref<MediaItem[]>([])
const loading = ref(true)
const error = ref('')
const type = ref('all')
const instance = ref('all')
const selected = ref<MediaItem | null>(null)
const videoError = ref(false)
const filtered = computed(() => items.value.filter((item) =>
  (type.value === 'all' || item.kind === type.value) &&
  (instance.value === 'all' || (instance.value === 'shared' ? item.instanceId === null : item.instanceId === instance.value)),
))
async function load() {
  loading.value = true
  error.value = ''
  try { items.value = await api.listMedia() }
  catch (e) { error.value = String(e) }
  finally { loading.value = false }
}
function view(item: MediaItem) { selected.value = item; videoError.value = false }
function openSelected() { if (selected.value) void tasks.guard(() => api.openMedia(selected.value!)) }
function openShared(source: 'sharedScreenshots' | 'sharedVideos') { void tasks.guard(() => api.openMediaFolder(source)) }
onMounted(load)
</script>

<template>
  <section class="mx-auto flex max-w-[1600px] flex-col gap-4 p-5">
    <div class="flex flex-wrap items-center gap-2">
      <h1 class="mr-auto text-xl font-bold">{{ t.gallery.title }}</h1>
      <button class="btn" @click="openShared('sharedScreenshots')"><FolderOpen :size="15" />{{ t.gallery.openScreenshots }}</button>
      <button class="btn" @click="openShared('sharedVideos')"><FolderOpen :size="15" />{{ t.gallery.openVideos }}</button>
      <button class="btn btn-icon" :aria-label="t.gallery.retry" @click="load"><RefreshCw :size="15" /></button>
    </div>
    <div class="flex flex-wrap gap-2">
      <label class="sr-only" for="gallery-type">{{ t.gallery.allTypes }}</label>
      <select id="gallery-type" v-model="type" class="input !w-auto">
        <option value="all">{{ t.gallery.allTypes }}</option><option value="image">{{ t.gallery.images }}</option><option value="video">{{ t.gallery.videos }}</option>
      </select>
      <label class="sr-only" for="gallery-instance">{{ t.gallery.allInstances }}</label>
      <select id="gallery-instance" v-model="instance" class="input !w-auto">
        <option value="all">{{ t.gallery.allInstances }}</option><option value="shared">{{ t.gallery.shared }}</option>
        <option v-for="item in instances.instances" :key="item.id" :value="item.id">{{ item.name }}</option>
      </select>
    </div>
    <div v-if="selected" class="card flex flex-col gap-3 p-3">
      <div class="flex items-center gap-2">
        <span class="min-w-0 flex-1 truncate font-semibold">{{ selected.fileName }}</span>
        <button class="btn" @click="openSelected"><ExternalLink :size="15" />{{ t.gallery.open }}</button>
        <button class="btn btn-icon" :aria-label="t.common.close" @click="selected = null"><X :size="16" /></button>
      </div>
      <img v-if="selected.kind === 'image'" :src="api.fileUrl(selected.path)" :alt="selected.fileName" class="max-h-[65vh] w-full object-contain" />
      <template v-else>
        <video :key="selected.path" :src="api.fileUrl(selected.path)" controls class="max-h-[65vh] w-full" @error="videoError = true" />
        <p v-if="videoError" role="alert" class="text-muted">{{ t.gallery.videoError }}</p>
      </template>
    </div>
    <p v-if="loading" class="py-10 text-center text-faint">{{ t.common.loading }}</p>
    <div v-else-if="error" role="alert" class="py-10 text-center"><p>{{ t.gallery.error }}</p><p class="mt-1 text-faint">{{ error }}</p><button class="btn mt-3" @click="load">{{ t.gallery.retry }}</button></div>
    <p v-else-if="!filtered.length" class="py-10 text-center text-faint">{{ t.gallery.empty }}</p>
    <ul v-else class="grid grid-cols-[repeat(auto-fill,minmax(190px,1fr))] gap-2.5">
      <li v-for="item in filtered" :key="`${item.source}:${item.instanceId}:${item.fileName}`">
        <button class="card group block w-full overflow-hidden text-left hover:border-accent/60" @click="view(item)">
          <img v-if="item.kind === 'image'" :src="api.fileUrl(item.path)" :alt="item.fileName" loading="lazy" class="aspect-video w-full bg-raised object-cover" />
          <span v-else class="flex aspect-video items-center justify-center bg-raised"><Film :size="32" class="text-faint" /></span>
          <span class="block truncate px-2 pt-1.5 text-[12px]">{{ item.fileName }}</span>
          <span class="block truncate px-2 pb-1.5 text-[11px] text-faint">{{ item.instanceName ?? t.gallery.shared }}</span>
        </button>
      </li>
    </ul>
  </section>
</template>
