<script setup lang="ts">
import { FolderOpen, RefreshCw, X } from '@lucide/vue'
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import * as api from '../api/commands'
import type { MediaItem } from '../api/types'
import { t } from '../i18n'
import { useInstancesStore } from '../stores/instances'
import { useTasksStore } from '../stores/tasks'
import SelectMenu from '../components/SelectMenu.vue'
import MediaActions from '../components/MediaActions.vue'
import ScreenshotEditor from '../components/ScreenshotEditor.vue'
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
const editing = computed(() => api.nativeScreenshotEditorAvailable && preview.value?.kind === 'image' ? preview.value : null)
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
  if (editing.value) return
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
function mediaKey(item: MediaItem) { return JSON.stringify([item.source, item.instanceId, item.fileName]) }
watch(filtered, (visible) => {
  const reconcile = (item: MediaItem | null) => item ? visible.find((candidate) => mediaKey(candidate) === mediaKey(item)) ?? null : null
  selected.value = reconcile(selected.value)
  preview.value = reconcile(preview.value)
  if (context.value && !reconcile(context.value.item)) context.value = null
}, { flush: 'sync' })
async function load() {
  loading.value = true
  error.value = ''
  try { items.value = await api.listMedia() }
  catch (e) { error.value = String(e) }
  finally { loading.value = false }
}
function select(item: MediaItem) {
  selected.value = item
  if (preview.value && mediaKey(preview.value) !== mediaKey(item)) preview.value = item
}
async function view(item: MediaItem) {
  if (preview.value) { select(item); return }
  selected.value = item
  preview.value = item
  await nextTick()
  previewPanel.value?.scrollIntoView({ block: 'nearest' })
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
      <div v-if="!editing" class="flex flex-wrap items-center gap-2">
        <span class="min-w-0 flex-1 truncate font-semibold" :title="preview.fileName">{{ preview.fileName }}</span>
        <MediaActions inline gallery-toolbar :item="preview" :shared="preview.instanceId === null" @changed="changed" />
        <button class="btn btn-icon" :aria-label="t.common.close" @click="preview = null"><X :size="16" /></button>
      </div>
      <ScreenshotEditor v-if="editing" :key="editing.path" :item="editing" inline @close="preview = null" @saved="load" @changed="changed" />
      <img v-else-if="preview.kind === 'image'" :src="api.fileUrl(preview.path)" :alt="preview.fileName" class="max-h-[40vh] w-full object-contain" />
      <VideoPlayer v-else :key="preview.path" :src="api.fileUrl(preview.path)" :title="preview.fileName" @open-external="openSelected" />
    </div>
    <p v-if="loading" class="py-10 text-center text-faint">{{ t.common.loading }}</p>
    <div v-else-if="error" role="alert" class="py-10 text-center"><p>{{ t.gallery.error }}</p><p class="mt-1 text-faint">{{ error }}</p><button class="btn mt-3" @click="load">{{ t.gallery.retry }}</button></div>
    <p v-else-if="!filtered.length" class="py-10 text-center text-faint">{{ t.gallery.empty }}</p>
    <ul v-else class="grid grid-cols-[repeat(auto-fill,minmax(190px,1fr))] gap-2.5">
      <li v-for="item in filtered" :key="mediaKey(item)">
        <button class="card group block w-full overflow-hidden text-left hover:border-accent/60" :class="selected !== null && mediaKey(selected) === mediaKey(item) ? '!border-accent !bg-accent/15' : ''" :aria-pressed="selected !== null && mediaKey(selected) === mediaKey(item)" @click="select(item)" @dblclick="view(item)" @keydown.enter.prevent="view(item)" @keydown="contextKey(item, $event)" @contextmenu="showContext(item, $event)">
          <img v-if="item.kind === 'image'" :src="api.fileUrl(item.path)" :alt="item.fileName" loading="lazy" class="aspect-video w-full bg-raised object-cover" />
          <VideoThumbnail v-else :src="api.fileUrl(item.path)" />
          <span class="block truncate px-2 pt-1.5 text-[12px]">{{ item.fileName }}</span>
          <span class="block truncate px-2 pb-1.5 text-[11px] text-faint">{{ item.instanceName ?? t.gallery.shared }}</span>
        </button>
      </li>
    </ul>
    <MediaActions v-if="context" :item="context.item" :x="context.x" :y="context.y" :shared="context.item.instanceId === null" @close="context = null" @edit="view(context!.item)" @changed="changed" />
  </section>
</template>
