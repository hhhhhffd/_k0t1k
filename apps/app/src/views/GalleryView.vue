<script setup lang="ts">
import { ExternalLink, FolderOpen, Pencil, RefreshCw, X } from '@lucide/vue'
import { computed, nextTick, onMounted, ref } from 'vue'
import * as api from '../api/commands'
import type { MediaItem } from '../api/types'
import { t } from '../i18n'
import { useInstancesStore } from '../stores/instances'
import { useTasksStore } from '../stores/tasks'
import CopyOriginalButton from '../components/CopyOriginalButton.vue'
import SelectMenu from '../components/SelectMenu.vue'
import MediaActions from '../components/MediaActions.vue'
import VideoPlayer from '../components/VideoPlayer.vue'
import VideoThumbnail from '../components/VideoThumbnail.vue'

const instances = useInstancesStore()
const tasks = useTasksStore()
const items = ref<MediaItem[]>([])
const loading = ref(true)
const error = ref('')
const type = ref('all')
const instance = ref('all')
const selected = ref<MediaItem | null>(null)
const preview = ref<MediaItem | null>(null)
const editing = ref(false)
const previewPanel = ref<HTMLElement | null>(null)
const typeOptions = computed(() => [
  { value: 'all', label: t.gallery.allTypes },
  { value: 'image', label: t.gallery.images },
  { value: 'video', label: t.gallery.videos },
])
const instanceOptions = computed(() => [
  { value: 'all', label: t.gallery.allInstances },
  { value: 'shared', label: t.gallery.shared },
  ...instances.instances.map((item) => ({ value: item.id, label: item.name })),
])
const context = ref<{ item: MediaItem; x: number; y: number } | null>(null)
function showContext(item: MediaItem, event: MouseEvent | KeyboardEvent) {
  event.preventDefault()
  selected.value = item
  const rect = (event.currentTarget as HTMLElement).getBoundingClientRect()
  context.value = { item, x: event instanceof MouseEvent && (event.clientX !== 0 || event.clientY !== 0) ? event.clientX : rect.left, y: event instanceof MouseEvent && (event.clientX !== 0 || event.clientY !== 0) ? event.clientY : rect.bottom }
}
function contextKey(item: MediaItem, event: KeyboardEvent) {
  if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) showContext(item, event)
}
async function changed() { preview.value = null; selected.value = null; await load() }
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
function select(item: MediaItem) {
  selected.value = item
  if (preview.value && preview.value.path !== item.path) preview.value = item
}
async function view(item: MediaItem) {
  const wasOpen = !!preview.value
  select(item)
  if (wasOpen) return
  preview.value = item
  await nextTick()
  previewPanel.value?.scrollIntoView({ block: 'nearest' })
}
async function edit(item: MediaItem) {
  if (editing.value || item.kind !== 'image') return
  editing.value = true
  try {
    await tasks.guard(async () => { await api.openScreenshotEditor(item); await load() })
  } finally { editing.value = false }
}
function openSelected() { if (preview.value) void tasks.guard(() => api.openMedia(preview.value!)) }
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
      <SelectMenu v-model="type" class="w-44" :options="typeOptions" :aria-label="t.gallery.allTypes" />
      <SelectMenu v-model="instance" class="w-44" :options="instanceOptions" :aria-label="t.gallery.allInstances" />
    </div>
    <div v-if="preview" ref="previewPanel" class="card flex flex-col gap-3 p-3">
      <div class="flex flex-wrap items-center gap-2">
        <span class="min-w-24 flex-1 truncate font-semibold">{{ preview.fileName }}</span>
        <CopyOriginalButton v-if="preview.kind === 'image'" :item="preview" />
        <button v-if="api.nativeScreenshotEditorAvailable && preview.kind === 'image'" class="btn" :disabled="editing" @click="edit(preview)"><Pencil :size="15" />{{ t.editor.open }}</button>
        <button v-if="preview.kind === 'image'" class="btn" @click="openSelected"><ExternalLink :size="15" />{{ t.gallery.open }}</button>
        <button class="btn btn-icon" :aria-label="t.common.close" @click="preview = null"><X :size="16" /></button>
      </div>
      <img v-if="preview.kind === 'image'" :src="api.fileUrl(preview.path)" :alt="preview.fileName" class="max-h-[65vh] w-full object-contain" />
      <VideoPlayer v-else :key="preview.path" :src="api.fileUrl(preview.path)" :title="preview.fileName" @open-external="openSelected" />
    </div>
    <p v-if="loading" class="py-10 text-center text-faint">{{ t.common.loading }}</p>
    <div v-else-if="error" role="alert" class="py-10 text-center"><p>{{ t.gallery.error }}</p><p class="mt-1 text-faint">{{ error }}</p><button class="btn mt-3" @click="load">{{ t.gallery.retry }}</button></div>
    <p v-else-if="!filtered.length" class="py-10 text-center text-faint">{{ t.gallery.empty }}</p>
    <ul v-else class="grid grid-cols-[repeat(auto-fill,minmax(190px,1fr))] gap-2.5">
      <li v-for="item in filtered" :key="`${item.source}:${item.instanceId}:${item.fileName}`">
        <button class="card group block w-full overflow-hidden text-left hover:border-accent/60" :class="selected === item ? '!border-accent !bg-accent/15' : ''" :aria-pressed="selected === item" @click="select(item)" @dblclick="view(item)" @keydown.enter.prevent="view(item)" @keydown="contextKey(item, $event)" @contextmenu="showContext(item, $event)">
          <img v-if="item.kind === 'image'" :src="api.fileUrl(item.path)" :alt="item.fileName" loading="lazy" class="aspect-video w-full bg-raised object-cover" />
          <VideoThumbnail v-else :src="api.fileUrl(item.path)" />
          <span class="block truncate px-2 pt-1.5 text-[12px]">{{ item.fileName }}</span>
          <span class="block truncate px-2 pb-1.5 text-[11px] text-faint">{{ item.instanceName ?? t.gallery.shared }}</span>
        </button>
      </li>
    </ul>
    <MediaActions v-if="context" :item="context.item" :x="context.x" :y="context.y" :shared="context.item.instanceId === null" @close="context = null" @preview="view(context!.item)" @edit="edit(context!.item)" @changed="changed" />
  </section>
</template>
