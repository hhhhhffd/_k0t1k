<script setup lang="ts">
import { ExternalLink, MoreHorizontal, Pencil } from '@lucide/vue'
import { computed, ref } from 'vue'
import * as api from '../api/commands'
import { t } from '../i18n'
import { useTasksStore } from '../stores/tasks'
import type { ScreenshotImage } from '../utils/screenshotImage'
import CopyOriginalButton from './CopyOriginalButton.vue'
import MediaActions from './MediaActions.vue'

const props = defineProps<{ item: ScreenshotImage; shared?: boolean; editing?: boolean }>()
const emit = defineEmits<{ preview: []; edit: []; changed: [] }>()
const tasks = useTasksStore()
const image = computed(() => props.item.source === 'screenshots' || props.item.source === 'sharedScreenshots')
const menu = ref<{ x: number; y: number } | null>(null)

function openExternal() {
  void tasks.guard(() => api.openMedia(props.item))
}

function showMenu(event: MouseEvent) {
  const rect = (event.currentTarget as HTMLElement).getBoundingClientRect()
  menu.value = { x: rect.left, y: rect.bottom }
}
</script>

<template>
  <div class="flex flex-wrap items-center gap-2">
    <template v-if="image">
      <button v-if="api.nativeScreenshotEditorAvailable" type="button" class="btn" :disabled="editing" @click="emit('edit')"><Pencil :size="15" aria-hidden="true" />{{ t.editor.open }}</button>
      <CopyOriginalButton :item="item" />
    </template>
    <button v-else type="button" class="btn" @click="openExternal"><ExternalLink :size="15" aria-hidden="true" />{{ t.gallery.open }}</button>
    <button type="button" class="btn" aria-haspopup="menu" :aria-expanded="!!menu" @click="showMenu"><MoreHorizontal :size="15" aria-hidden="true" />{{ t.mediaMenu.more }}</button>
    <MediaActions v-if="menu" :item="item" :x="menu.x" :y="menu.y" :shared="shared" :editing="editing" @close="menu = null" @preview="emit('preview')" @edit="emit('edit')" @changed="emit('changed')" />
  </div>
</template>
