<script setup lang="ts">
import { Clipboard, Copy, ExternalLink, Eye, FolderOpen, Pencil, Scissors, Trash2 } from '@lucide/vue'
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import * as api from '../api/commands'
import { t } from '../i18n'
import { useTasksStore } from '../stores/tasks'
import { copyOriginalScreenshot, type ScreenshotImage } from '../utils/screenshotImage'
import ConfirmDialog from './ConfirmDialog.vue'
import ContextMenu from './ContextMenu.vue'
import ModalDialog from './ModalDialog.vue'

const props = defineProps<{
  item: ScreenshotImage
  x: number
  y: number
  shared?: boolean
  editing?: boolean
}>()
const emit = defineEmits<{ close: []; preview: []; edit: []; changed: [] }>()
const tasks = useTasksStore()
const menuOpen = ref(true)
const dialog = ref<'delete' | 'rename' | null>(null)
const newName = ref(props.item.fileName)
const busy = ref(false)
const image = computed(() => props.item.source === 'screenshots' || props.item.source === 'sharedScreenshots')
const valid = computed(() => {
  const name = newName.value
  return !!name && name !== '.' && name !== '..' && !/[\\/:*?"<>|\x00-\x1f\x7f]/.test(name) &&
    (image.value ? /\.(png|jpe?g)$/i : /\.(mp4|webm|mkv|mov|avi|m4v)$/i).test(name)
})
const items = computed(() => [
  { label: t.gallery.preview, icon: Eye, groupBefore: t.mediaMenu.view, action: () => { emit('preview'); emit('close') } },
  ...(image.value && api.nativeScreenshotEditorAvailable ? [{ label: t.editor.open, icon: Pencil, disabled: props.editing, action: () => { emit('edit'); emit('close') } }] : []),
  { label: t.gallery.open, icon: ExternalLink, action: () => { void tasks.guard(() => api.openMedia(props.item)); emit('close') } },
  ...(api.isTauri && navigator.userAgent.includes('Windows') ? [
    { label: t.gallery.openWith, icon: ExternalLink, action: () => { void tasks.guard(() => api.openMediaWith(props.item)); emit('close') } },
  ] : []),
  ...(image.value ? [{ label: t.editor.copyOriginal, icon: Copy, separatorBefore: true, groupBefore: t.mediaMenu.clipboard, action: () => {
    void tasks.guard(async () => {
      await copyOriginalScreenshot(props.item)
      tasks.toast(t.editor.originalCopied, 'ok')
    })
    emit('close')
  } }] : []),
  ...(api.isTauri && navigator.userAgent.includes('Windows') ? [
    { label: t.gallery.copyFile, icon: Clipboard, separatorBefore: !image.value, groupBefore: image.value ? undefined : t.mediaMenu.clipboard, action: () => { void tasks.guard(() => api.copyMediaFile(props.item, false)); emit('close') } },
    { label: t.gallery.cutFile, icon: Scissors, action: () => { void tasks.guard(() => api.copyMediaFile(props.item, true)); emit('close') } },
  ] : []),
  { label: t.gallery.reveal, icon: FolderOpen, separatorBefore: true, groupBefore: t.mediaMenu.file, action: () => { void tasks.guard(() => api.revealMedia(props.item)); emit('close') } },
  { label: t.gallery.rename, icon: Pencil, action: () => { dialog.value = 'rename' } },
  { label: t.common.delete, icon: Trash2, separatorBefore: true, danger: true, action: () => { dialog.value = 'delete' } },
])
watch(menuOpen, (open) => { if (!open && !dialog.value) emit('close') })
const previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
void nextTick(() => document.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus())
onBeforeUnmount(() => previousFocus?.focus())
function remove() { return run(() => api.deleteMedia(props.item)) }
function rename() { if (valid.value) return run(() => api.renameMedia(props.item, newName.value)) }
async function run(action: () => Promise<void>) {
  if (busy.value) return
  busy.value = true
  try {
    await action()
    emit('changed')
    emit('close')
  } catch (error) {
    tasks.reportError(error)
  } finally { busy.value = false }
}
</script>

<template>
  <ContextMenu v-if="menuOpen" :x="x" :y="y" :items="items" @close="menuOpen = false" />
  <ConfirmDialog v-if="dialog === 'delete'" :title="t.gallery.deleteConfirm" :text="`${item.fileName}${shared ? ` — ${t.gallery.sharedDelete}` : ''}`" @close="emit('close')" @confirm="remove" />
  <ModalDialog v-if="dialog === 'rename'" :title="t.gallery.rename" size="sm" @close="emit('close')">
    <form id="media-rename" @submit.prevent="rename">
      <input v-model="newName" class="input w-full" :aria-label="t.gallery.rename" autofocus />
      <p v-if="!valid" role="alert" class="mt-2 text-danger">{{ t.gallery.renameInvalid }}</p>
    </form>
    <template #footer>
      <button class="btn" @click="emit('close')">{{ t.common.cancel }}</button>
      <button class="btn btn-primary" form="media-rename" type="submit" :disabled="!valid || busy">{{ t.gallery.rename }}</button>
    </template>
  </ModalDialog>
</template>
