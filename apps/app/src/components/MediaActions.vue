<script setup lang="ts">
import { Clipboard, Copy, ExternalLink, FolderOpen, MoreHorizontal, Pencil, Scissors, Trash2 } from '@lucide/vue'
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import * as api from '../api/commands'
import { t } from '../i18n'
import { useTasksStore } from '../stores/tasks'
import { copyOriginalScreenshot, type ScreenshotImage } from '../utils/screenshotImage'
import ConfirmDialog from './ConfirmDialog.vue'
import ContextMenu, { type MenuItem } from './ContextMenu.vue'
import ModalDialog from './ModalDialog.vue'
import UiIcon from './UiIcon.vue'

const props = withDefaults(defineProps<{
  item: ScreenshotImage
  x?: number
  y?: number
  shared?: boolean
  editing?: boolean
  inline?: boolean
  galleryToolbar?: boolean
  inEditor?: boolean
  protectOriginal?: boolean
}>(), { x: 0, y: 0 })
const emit = defineEmits<{ close: []; edit: []; changed: [] }>()
const tasks = useTasksStore()
const menuOpen = ref(true)
const toolbarMenu = ref<{ x: number; y: number } | null>(null)
const canCopyFile = api.isTauri && navigator.userAgent.includes('Windows')
function showToolbarMenu(event: MouseEvent) {
  const rect = (event.currentTarget as HTMLElement).getBoundingClientRect()
  toolbarMenu.value = { x: rect.left, y: rect.bottom }
  void nextTick(() => document.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus())
}
function copyPrimary() {
  void tasks.guard(async () => {
    if (image.value) {
      await copyOriginalScreenshot(props.item)
      tasks.toast(t.editor.originalCopied, 'ok')
    } else {
      await api.copyMediaFile(props.item, false)
    }
  })
}
const dialog = ref<'delete' | 'rename' | null>(null)
const dialogItem = ref<ScreenshotImage>(props.item)
const newName = ref(props.item.fileName)
const busy = ref(false)
const image = computed(() => props.item.source === 'screenshots' || props.item.source === 'sharedScreenshots')
const valid = computed(() => {
  const name = newName.value
  return !!name && name !== '.' && name !== '..' && !/[\\/:*?"<>|\x00-\x1f\x7f]/.test(name) &&
    (dialogItem.value.source === 'screenshots' || dialogItem.value.source === 'sharedScreenshots' ? /\.(png|jpe?g)$/i : /\.(mp4|webm|mkv|mov|avi|m4v)$/i).test(name)
})
function closeMenu() { if (!props.inline) emit('close') }
function openDialog(kind: 'delete' | 'rename') {
  dialogItem.value = props.item
  newName.value = props.item.fileName
  dialog.value = kind
}
function closeDialog() {
  if (busy.value) return
  dialog.value = null
  closeMenu()
}
const items = computed<MenuItem[]>(() => [
  ...(!props.inline && image.value && api.nativeScreenshotEditorAvailable ? [{ label: t.editor.open, icon: Pencil, groupBefore: t.mediaMenu.view, disabled: props.editing, action: () => { emit('edit'); closeMenu() } }] : []),
  { label: t.gallery.open, title: t.gallery.openDefault, icon: ExternalLink, action: () => { void tasks.guard(() => api.openMedia(props.item)); closeMenu() } },
  ...(api.isTauri && navigator.userAgent.includes('Windows') ? [
    { label: t.gallery.openWith, icon: ExternalLink, action: () => { void tasks.guard(() => api.openMediaWith(props.item)); closeMenu() } },
  ] : []),
  ...(image.value && !props.inEditor ? [{ label: t.editor.copyOriginal, icon: Copy, separatorBefore: true, groupBefore: t.mediaMenu.clipboard, action: () => {
    void tasks.guard(async () => {
      await copyOriginalScreenshot(props.item)
      tasks.toast(t.editor.originalCopied, 'ok')
    })
    closeMenu()
  } }] : []),
  ...(api.isTauri && navigator.userAgent.includes('Windows') ? [
    ...(!props.inEditor ? [{ label: t.gallery.copyFile, icon: Clipboard, separatorBefore: !image.value, groupBefore: image.value ? undefined : t.mediaMenu.clipboard, action: () => { void tasks.guard(() => api.copyMediaFile(props.item, false)); closeMenu() } }] : []),
    { label: t.gallery.cutFile, icon: Scissors, disabled: props.protectOriginal, action: () => { void tasks.guard(() => api.copyMediaFile(props.item, true)); closeMenu() } },
  ] : []),
  { label: t.gallery.reveal, icon: FolderOpen, separatorBefore: true, groupBefore: t.mediaMenu.file, action: () => { void tasks.guard(() => api.revealMedia(props.item)); closeMenu() } },
  { label: t.gallery.rename, icon: Pencil, disabled: props.protectOriginal || busy.value, action: () => openDialog('rename') },
  { label: t.common.delete, icon: Trash2, separatorBefore: true, danger: true, disabled: props.protectOriginal || busy.value, action: () => openDialog('delete') },
])
const toolbarItems = computed(() => items.value.filter((item) =>
  item.label !== t.common.delete && item.label !== t.editor.copyOriginal &&
  (image.value || (item.label !== t.gallery.copyFile && item.label !== t.gallery.open)),
))
watch(menuOpen, (open) => { if (!open && !dialog.value) closeMenu() })
const previousFocus = !props.inline && document.activeElement instanceof HTMLElement ? document.activeElement : null
if (!props.inline) void nextTick(() => document.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus())
onBeforeUnmount(() => previousFocus?.focus())
function remove() { if (!props.protectOriginal) return run(() => api.deleteMedia(dialogItem.value)) }
function rename() { if (!props.protectOriginal && valid.value) return run(() => api.renameMedia(dialogItem.value, newName.value)) }
async function run(action: () => Promise<void>) {
  if (busy.value) return
  busy.value = true
  try {
    await action()
    dialog.value = null
    emit('changed')
    closeMenu()
  } catch (error) {
    tasks.reportError(error)
  } finally { busy.value = false }
}
</script>

<template>
  <div v-if="inline && galleryToolbar" class="flex flex-wrap items-center gap-2" role="group" :aria-label="t.mediaMenu.file">
    <button v-if="image || canCopyFile" type="button" class="btn btn-primary" @click="copyPrimary"><Copy :size="15" aria-hidden="true" />{{ image ? t.gallery.copyImage : t.gallery.copyVideo }}</button>
    <button type="button" class="btn btn-icon" :aria-label="t.gallery.moreActions" :title="t.gallery.moreActions" :aria-expanded="!!toolbarMenu" aria-haspopup="menu" @click="showToolbarMenu"><MoreHorizontal :size="16" /></button>
    <button type="button" class="btn btn-icon text-danger" :aria-label="t.common.delete" :title="t.common.delete" :disabled="protectOriginal || busy" @click="openDialog('delete')"><Trash2 :size="16" /></button>
    <ContextMenu v-if="toolbarMenu" :x="toolbarMenu.x" :y="toolbarMenu.y" :items="toolbarItems" @close="toolbarMenu = null" />
  </div>
  <div v-else-if="inline" class="flex flex-wrap items-center gap-2" role="group" :aria-label="t.mediaMenu.file">
    <button v-for="action in items" :key="action.label" type="button" class="btn inline-flex items-center gap-2" :class="{ 'text-danger': action.danger }" :disabled="action.disabled" :title="action.disabled && protectOriginal ? t.editor.protectOriginal : (action.title ?? action.label)" @click="action.action()">
      <UiIcon :name="action.iconKey ?? ''" :icon="action.icon" :size="15" />
      {{ action.label }}
    </button>
  </div>
  <ContextMenu v-else-if="menuOpen" :x="x" :y="y" :items="items" @close="menuOpen = false" />
  <ConfirmDialog v-if="dialog === 'delete'" :title="t.gallery.deleteConfirm" :text="`${dialogItem.fileName}${shared ? ` — ${t.gallery.sharedDelete}` : ''}`" @close="closeDialog" @confirm="remove" />
  <ModalDialog v-if="dialog === 'rename'" :title="t.gallery.rename" size="sm" @close="closeDialog">
    <form id="media-rename" @submit.prevent="rename">
      <input v-model="newName" class="input w-full" :aria-label="t.gallery.rename" autofocus />
      <p v-if="!valid" role="alert" class="mt-2 text-danger">{{ t.gallery.renameInvalid }}</p>
    </form>
    <template #footer>
      <button class="btn" @click="closeDialog">{{ t.common.cancel }}</button>
      <button class="btn btn-primary" form="media-rename" type="submit" :disabled="!valid || busy">{{ t.gallery.rename }}</button>
    </template>
  </ModalDialog>
</template>
