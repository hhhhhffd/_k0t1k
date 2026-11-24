<script setup lang="ts">
import { FolderOpen, Pencil, Trash2 } from '@lucide/vue'
import { computed, onMounted, ref, watch } from 'vue'
import * as api from '../../api/commands'
import type { Screenshot } from '../../api/types'
import { t } from '../../i18n'
import { useTasksStore } from '../../stores/tasks'
import { formatBytes, formatRelative } from '../../utils/format'
import type { ScreenshotImage } from '../../utils/screenshotImage'
import { useMarquee } from '../../utils/useMarquee'
import { useViewMode } from '../../utils/useViewMode'
import ConfirmDialog from '../ConfirmDialog.vue'
import MarqueeBox from '../MarqueeBox.vue'
import MediaActions from '../MediaActions.vue'
import ScreenshotEditor from '../ScreenshotEditor.vue'
import ViewToggle from '../ViewToggle.vue'
import ScreenshotViewer from './ScreenshotViewer.vue'

const props = defineProps<{ instanceId: string; shared: boolean }>()
const tasks = useTasksStore()

const shots = ref<Screenshot[]>([])
const loading = ref(true)
const viewing = ref<number | null>(null)
const editing = ref<ScreenshotImage | null>(null)
const deleting = ref<Screenshot[]>([])
const view = useViewMode('screenshots', 'tiles')
const selected = ref(new Set<string>())
const selectedShots = computed(() => shots.value.filter((s) => selected.value.has(s.fileName)))
const context = ref<{ shot: Screenshot; index: number; x: number; y: number } | null>(null)
const mediaRef = (shot: Screenshot) => ({ source: 'screenshots' as const, instanceId: props.instanceId, fileName: shot.fileName, path: shot.path })
function showContext(index: number, event: MouseEvent | KeyboardEvent) {
  event.preventDefault()
  const shot = shots.value[index]!
  selected.value = new Set([shot.fileName])
  const rect = (event.currentTarget as HTMLElement).getBoundingClientRect()
  const mouse = event instanceof MouseEvent && (event.clientX !== 0 || event.clientY !== 0)
  context.value = { shot, index, x: mouse ? event.clientX : rect.left, y: mouse ? event.clientY : rect.bottom }
}
function contextKey(index: number, event: KeyboardEvent) {
  if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) showContext(index, event)
}

function onShotClick(index: number, e: MouseEvent) {
  const name = shots.value[index]!.fileName
  const next = new Set(e.ctrlKey || e.metaKey || e.shiftKey ? selected.value : [])
  if (e.shiftKey && anchor !== null) {
    const [from, to] = [anchor, index].sort((a, b) => a - b)
    shots.value.slice(from!, to! + 1).forEach((s) => next.add(s.fileName))
  } else if (next.has(name) && (e.ctrlKey || e.metaKey)) {
    next.delete(name)
  } else {
    next.add(name)
  }
  if (!e.shiftKey) anchor = index
  selected.value = next
}
let anchor: number | null = null
function onKey(e: KeyboardEvent) {
  if (editing.value) return
  if (e.code === 'KeyA' && (e.ctrlKey || e.metaKey)) {
    e.preventDefault()
    selected.value = new Set(shots.value.map((s) => s.fileName))
  } else if (e.key === 'Delete' && selectedShots.value.length) {
    deleting.value = selectedShots.value
  } else if (e.key === 'Escape') {
    selected.value = new Set()
  }
}
const tabRoot = ref<HTMLElement | null>(null)
const { box } = useMarquee(selected, tabRoot, onKey)

async function load() {
  loading.value = true
  shots.value = (await tasks.guard(() => api.listScreenshots(props.instanceId))) ?? []
  selected.value = new Set([...selected.value].filter((name) => shots.value.some((s) => s.fileName === name)))
  loading.value = false
}
onMounted(load)
watch(() => props.instanceId, load)

const openFolder = () => tasks.guard(() => api.openScreenshotsFolder(props.instanceId))
function edit(shot: Screenshot) {
  if (editing.value) return
  const index = shots.value.findIndex((item) => item.fileName === shot.fileName)
  if (index < 0) return
  viewing.value = index
  editing.value = mediaRef(shot)
}
async function reloadEdited() {
  const name = viewing.value !== null ? shots.value[viewing.value]?.fileName : null
  await load()
  if (name && viewing.value !== null) {
    const index = shots.value.findIndex((shot) => shot.fileName === name)
    viewing.value = index >= 0 ? index : null
  }
}

async function confirmDelete() {
  const doomed = deleting.value
  deleting.value = []
  if (!doomed.length) return
  await tasks.guard(async () => {
    for (const shot of doomed) await api.deleteMedia(mediaRef(shot))
  })
  // Reload even after a failure: the shots deleted before it must leave the grid and the selection.
  await load()
  if (viewing.value !== null) viewing.value = shots.value.length ? Math.min(viewing.value, shots.value.length - 1) : null
}
</script>

<template>
  <div ref="tabRoot" class="flex flex-col gap-3">
    <p v-if="shared" class="flex items-center gap-2 text-muted">
      <span class="badge badge-accent">{{ t.sharedFolder.badge }}</span>{{ t.shots.sharedNote }}
    </p>
    <div class="flex items-center gap-2">
      <span class="mr-auto text-faint">{{ t.shots.count(shots.length) }}</span>
      <button v-if="api.nativeScreenshotEditorAvailable && selectedShots.length === 1" class="btn" :disabled="!!editing" @click="edit(selectedShots[0]!)"><Pencil :size="15" />{{ t.editor.open }}</button>
      <button v-if="selectedShots.length" class="btn btn-danger" @click="deleting = selectedShots">
        <Trash2 :size="15" />{{ t.common.delete }} ({{ selectedShots.length }})
      </button>
      <ViewToggle v-model="view" />
      <button class="btn" @click="openFolder"><FolderOpen :size="15" />{{ t.shots.openFolder }}</button>
    </div>

    <div class="flex min-h-[40vh] flex-col outline-none" @dragstart.prevent>
      <p v-if="loading" class="py-10 text-center text-faint">{{ t.common.loading }}</p>
      <p v-else-if="!shots.length" class="py-10 text-center text-faint">{{ t.shots.empty }}</p>
      <ul
        v-else
        :class="view === 'tiles' ? 'grid grid-cols-[repeat(auto-fill,minmax(clamp(190px,15vw,340px),1fr))] gap-2.5' : 'flex flex-col gap-1.5'"
      >
        <li v-for="(s, i) in shots" :key="s.fileName">
          <div
            role="button"
            tabindex="0"
            :data-select-key="s.fileName"
            class="card group w-full cursor-pointer overflow-hidden text-left transition-colors hover:border-accent/60"
            :class="[view === 'tiles' ? 'block' : 'flex items-center gap-3 p-1.5', selected.has(s.fileName) ? '!border-accent !bg-accent/15' : '']"
            :aria-pressed="selected.has(s.fileName)"
            @click="onShotClick(i, $event)"
            @dblclick="viewing = i"
            @keydown.enter.self.prevent="viewing = i"
            @keydown="contextKey(i, $event)"
            @contextmenu="showContext(i, $event)"
          >
            <template v-if="view === 'tiles'">
              <img :src="api.fileUrl(s.path)" :alt="s.fileName" loading="lazy" decoding="async" class="aspect-video w-full bg-raised object-cover" />
              <span class="block truncate px-2 py-1.5 text-[12px] text-muted">{{ s.fileName }}</span>
            </template>
            <template v-else>
              <img :src="api.fileUrl(s.path)" :alt="s.fileName" loading="lazy" decoding="async" class="aspect-video h-12 shrink-0 rounded-md bg-raised object-cover" />
              <span class="min-w-0 flex-1 truncate text-[12.5px]">{{ s.fileName }}</span>
              <span class="w-28 shrink-0 truncate text-[12.5px] text-faint">{{ formatRelative(new Date(s.modified).toISOString()) }}</span>
              <span class="w-20 shrink-0 pr-2 text-right text-[12.5px] text-faint">{{ formatBytes(s.size) }}</span>
            </template>
          </div>
        </li>
      </ul>
    </div>
    <MarqueeBox :box="box" />
    <MediaActions v-if="context" :item="mediaRef(context.shot)" :x="context.x" :y="context.y" :shared="shared" @close="context = null" @preview="viewing = context!.index" @edit="edit(context!.shot)" @changed="load" />

    <ScreenshotViewer
      v-if="viewing !== null"
      :index="viewing"
      :instance-id="instanceId"
      :shared="shared"
      :editing="!!editing"
      @update:index="viewing = $event"
      :shots="shots"
      @edit="edit"
      @changed="reloadEdited"
      @delete="deleting = [$event]"
      @close="viewing = null"
    >
      <template #editor>
        <ScreenshotEditor v-if="editing" :item="editing" inline @close="editing = null" @saved="reloadEdited" />
      </template>
    </ScreenshotViewer>

    <ConfirmDialog
      v-if="deleting.length"
      :title="deleting.length > 1 ? t.shots.deleteMany(deleting.length) : t.shots.delete"
      :text="`${deleting.map((s) => s.fileName).join(', ')}${shared ? ` — ${t.gallery.sharedDelete}` : ''}`"
      @confirm="confirmDelete"
      @close="deleting = []"
    />
  </div>
</template>
