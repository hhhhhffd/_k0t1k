<script setup lang="ts">
import { ArrowUpRight, Circle, Copy, Crop, Droplet, EyeOff, Grid3X3, Hash, Highlighter, Minus, MousePointer2, Pencil, Redo2, Save, Square, Trash2, Type, Undo2 } from '@lucide/vue'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import * as api from '../api/commands'
import type { MediaSource } from '../api/types'
import { t } from '../i18n'
import { useTasksStore } from '../stores/tasks'
import { errorMessage } from '../utils/format'
import { boundsBetween, hitMark, markBounds, renderEditor, translateMark, type Bounds, type DrawTool, type Mark, type Point } from '../utils/screenshotEditor'
import ModalDialog from './ModalDialog.vue'

type EditItem = { source: MediaSource; instanceId: string | null; fileName: string; path: string }
type Tool = 'select' | 'crop' | DrawTool
type Snapshot = { crop: Bounds; marks: Mark[] }
type Gesture = { pointer: number; start: Point; end: Point } & (
  { mode: 'draw'; mark: Mark } | { mode: 'move'; index: number; original: Mark } | { mode: 'crop' }
)

const props = defineProps<{ item: EditItem }>()
const emit = defineEmits<{ close: []; saved: [fileName: string] }>()
const tasks = useTasksStore()
const tools = [
  { kind: 'select', icon: MousePointer2 }, { kind: 'crop', icon: Crop },
  { kind: 'arrow', icon: ArrowUpRight }, { kind: 'line', icon: Minus }, { kind: 'pen', icon: Pencil },
  { kind: 'rectangle', icon: Square }, { kind: 'ellipse', icon: Circle },
  { kind: 'text', icon: Type }, { kind: 'step', icon: Hash }, { kind: 'highlight', icon: Highlighter },
  { kind: 'blur', icon: Droplet }, { kind: 'pixelate', icon: Grid3X3 }, { kind: 'redact', icon: EyeOff },
] as const
const MAX_PIXELS = 24_000_000
const MAX_HISTORY = 60
const original = shallowRef<ImageBitmap | null>(null)
const current = shallowRef<Snapshot | null>(null)
const lastExported = shallowRef<Snapshot | null>(null)
const previous = shallowRef<Snapshot[]>([])
const following = shallowRef<Snapshot[]>([])
const gesture = shallowRef<Gesture | null>(null)
const selected = ref<number | null>(null)
const tool = ref<Tool>('arrow')
const color = ref('#ff5147')
const width = ref(4)
const text = ref('')
const zoom = ref<'fit' | 'actual'>('fit')
const viewport = ref<HTMLElement | null>(null)
const available = ref({ width: 1, height: 1 })
const canvas = ref<HTMLCanvasElement | null>(null)
const error = ref('')
const loading = ref(true)
const busy = ref(false)
const discard = ref(false)
const textInput = ref<HTMLInputElement | null>(null)
let observer: ResizeObserver | undefined
let keepActive: ReturnType<typeof setInterval> | undefined
let repaint = 0
let disposed = false
const focusBefore = document.activeElement instanceof HTMLElement ? document.activeElement : null

const dirty = computed(() => !!current.value && current.value !== lastExported.value)
const activeMark = computed(() => selected.value === null ? null : current.value?.marks[selected.value] ?? null)
const scale = computed(() => {
  const crop = current.value?.crop
  if (!crop || zoom.value === 'actual') return 1
  return Math.min(1, available.value.width / crop.width, available.value.height / crop.height)
})
const canvasStyle = computed(() => ({
  width: `${Math.max(1, (current.value?.crop.width ?? 1) * scale.value)}px`,
  height: `${Math.max(1, (current.value?.crop.height ?? 1) * scale.value)}px`,
}))

function notifyEditing() {
  void api.noteUpdateActivity().catch((error: unknown) => console.warn('cannot report screenshot editing activity', error))
}
watch(dirty, (editing) => {
  clearInterval(keepActive)
  if (editing) {
    // A background update must not discard a draft when the user switches windows.
    notifyEditing()
    keepActive = setInterval(notifyEditing, 20_000)
  }
})

async function load() {
  try {
    let blob: Blob
    if (api.isTauri) blob = new Blob([await api.readMediaForEdit(props.item)])
    else {
      const response = await fetch(api.fileUrl(props.item.path))
      if (!response.ok) throw new Error(t.editor.loadFailed)
      blob = await response.blob()
    }
    const bitmap = await createImageBitmap(blob)
    if (disposed || bitmap.width * bitmap.height > MAX_PIXELS || !bitmap.width || !bitmap.height) {
      bitmap.close()
      if (!disposed) throw new Error(t.editor.tooLarge)
      return
    }
    original.value = bitmap
    const start = { crop: { x: 0, y: 0, width: bitmap.width, height: bitmap.height }, marks: [] }
    current.value = start
    lastExported.value = start
  } catch (e) {
    error.value = errorMessage(e)
  } finally { loading.value = false }
}

function draftMarks(state: Snapshot) {
  const drag = gesture.value
  if (drag?.mode === 'draw') return [...state.marks, drag.mark]
  if (drag?.mode === 'move') {
    return state.marks.map((mark, i) => i === drag.index ? translateMark(drag.original, drag.end.x - drag.start.x, drag.end.y - drag.start.y) : mark)
  }
  return state.marks
}

function queuePaint() {
  if (repaint) return
  repaint = requestAnimationFrame(() => {
    repaint = 0
    const state = current.value
    const image = original.value
    const target = canvas.value
    if (!state || !image || !target) return
    const marks = draftMarks(state)
    renderEditor(target, image, state.crop, marks)
    const ctx = target.getContext('2d')
    if (!ctx) return
    const drag = gesture.value
    const bounds = drag?.mode === 'crop'
      ? boundsBetween(drag.start, drag.end)
      : tool.value === 'select' && selected.value !== null && marks[selected.value]
        ? markBounds(marks[selected.value]!)
        : null
    if (!bounds) return
    ctx.save()
    const unit = 1 / Math.max(scale.value, 0.05)
    ctx.lineWidth = Math.max(1, unit)
    ctx.setLineDash([5 * unit, 3 * unit])
    ctx.strokeStyle = '#ffffff'
    ctx.shadowColor = '#151515'
    ctx.shadowBlur = 3
    ctx.strokeRect(bounds.x - state.crop.x, bounds.y - state.crop.y, bounds.width, bounds.height)
    ctx.restore()
  })
}
watch([original, current, canvas, tool, gesture, selected, scale], queuePaint, { flush: 'post' })

function commit(next: Snapshot) {
  if (!current.value) return
  previous.value = [...previous.value, current.value].slice(-MAX_HISTORY)
  current.value = next
  following.value = []
}
function undo() {
  const before = previous.value[previous.value.length - 1]
  if (!before || !current.value || busy.value) return
  following.value = [...following.value, current.value]
  previous.value = previous.value.slice(0, -1)
  current.value = before
  selected.value = null
  gesture.value = null
}
function redo() {
  const after = following.value[following.value.length - 1]
  if (!after || !current.value || busy.value) return
  previous.value = [...previous.value, current.value].slice(-MAX_HISTORY)
  following.value = following.value.slice(0, -1)
  current.value = after
  selected.value = null
  gesture.value = null
}
function choose(kind: Tool) {
  tool.value = kind
  if (kind !== 'select') selected.value = null
  if (kind === 'text') void nextTick(() => textInput.value?.focus())
}

function pointAt(event: PointerEvent): Point | null {
  const crop = current.value?.crop
  const rect = canvas.value?.getBoundingClientRect()
  if (!crop || !rect || !rect.width || !rect.height) return null
  const clamp = (value: number, max: number) => Math.max(0, Math.min(max, value))
  return {
    x: crop.x + clamp((event.clientX - rect.left) * crop.width / rect.width, crop.width),
    y: crop.y + clamp((event.clientY - rect.top) * crop.height / rect.height, crop.height),
  }
}
function pointerDown(event: PointerEvent) {
  if (event.button !== 0 || !event.isPrimary || !current.value || busy.value || gesture.value) return
  const point = pointAt(event)
  if (!point) return
  const state = current.value
  const kind = tool.value
  discard.value = false
  if (kind === 'text' && !text.value.trim()) {
    textInput.value?.focus()
    return
  }
  canvas.value?.focus({ preventScroll: true })
  if (kind === 'text' || kind === 'step') {
    const step = state.marks.reduce((max, mark) => Math.max(max, mark.step ?? 0), 0) + 1
    const mark: Mark = { kind, points: [point], color: color.value, width: width.value,
      ...(kind === 'text' ? { text: text.value.trim() } : { step }) }
    commit({ ...state, marks: [...state.marks, mark] })
    return
  }
  const start = { pointer: event.pointerId, start: point, end: point }
  if (kind === 'select') {
    let index = state.marks.length - 1
    const tolerance = Math.max(4, 6 / scale.value)
    while (index >= 0 && !hitMark(state.marks[index]!, point, tolerance)) index--
    selected.value = index < 0 ? null : index
    if (index < 0) return
    gesture.value = { ...start, mode: 'move', index, original: state.marks[index]! }
  } else if (kind === 'crop') {
    gesture.value = { ...start, mode: 'crop' }
  } else {
    gesture.value = { ...start, mode: 'draw', mark: { kind, points: [point], color: kind === 'redact' ? '#000000' : color.value, width: width.value } }
  }
  canvas.value?.setPointerCapture(event.pointerId)
}
function pointerMove(event: PointerEvent) {
  const drag = gesture.value
  if (!drag || drag.pointer !== event.pointerId) return
  const end = pointAt(event)
  if (!end) return
  if (drag.mode === 'draw') {
    const points = drag.mark.points
    const next = drag.mark.kind === 'pen' ? [...points.slice(-4095), end] : [drag.start, end]
    gesture.value = { ...drag, end, mark: { ...drag.mark, points: next } }
  } else gesture.value = { ...drag, end }
}
function pointerUp(event: PointerEvent) {
  if (gesture.value?.pointer !== event.pointerId) return
  pointerMove(event)
  const drag = gesture.value
  const state = current.value
  gesture.value = null
  if (!drag || !state) return
  const dx = drag.end.x - drag.start.x, dy = drag.end.y - drag.start.y
  if (drag.mode === 'draw') {
    if (drag.mark.kind === 'pen' || Math.hypot(dx, dy) >= 1) commit({ ...state, marks: [...state.marks, drag.mark] })
  } else if (drag.mode === 'move' && Math.hypot(dx, dy) >= 1) {
    commit({ ...state, marks: state.marks.map((mark,i) => i === drag.index ? translateMark(mark, dx, dy) : mark) })
  } else if (drag.mode === 'crop') {
    const b = boundsBetween(drag.start, drag.end)
    if (b.width < 2 || b.height < 2) return
    const x = Math.floor(b.x), y = Math.floor(b.y)
    commit({ ...state, crop: { x, y, width: Math.ceil(b.x + b.width) - x, height: Math.ceil(b.y + b.height) - y } })
    choose('select')
  }
}
function deleteMark() {
  const index = selected.value
  if (index === null || !current.value || busy.value) return
  commit({ ...current.value, marks: current.value.marks.filter((_, i) => i !== index) })
  selected.value = null
}
function changeText(event: SubmitEvent) {
  if (!(event.currentTarget instanceof HTMLFormElement)) return
  const value = String(new FormData(event.currentTarget).get('text') ?? '')
  if (!current.value || selected.value === null || activeMark.value?.kind !== 'text' || !value.trim()) return
  const index = selected.value
  commit({ ...current.value, marks: current.value.marks.map((mark,i) => i === index ? { ...mark, text: value.trim() } : mark) })
}

function png(target: HTMLCanvasElement): Promise<Blob> {
  return new Promise((resolve, reject) => target.toBlob((blob) => blob ? resolve(blob) : reject(new Error(t.editor.encodeFailed)), 'image/png'))
}
async function output(copy: boolean) {
  const state = current.value, image = original.value
  if (!state || !image || busy.value) return
  busy.value = true
  error.value = ''
  const target = document.createElement('canvas')
  try {
    renderEditor(target, image, state.crop, state.marks)
    if (copy && api.isTauri && navigator.userAgent.includes('Windows')) {
      const ctx = target.getContext('2d')
      if (!ctx) throw new Error(t.editor.encodeFailed)
      const pixels = ctx.getImageData(0, 0, target.width, target.height).data
      await api.copyEditedImage(new Uint8Array(pixels.buffer, pixels.byteOffset, pixels.byteLength), target.width, target.height)
    } else if (copy) {
      if (!navigator.clipboard?.write || typeof ClipboardItem === 'undefined') throw new Error(t.editor.copyUnavailable)
      await navigator.clipboard.write([new ClipboardItem({ 'image/png': png(target) })])
    } else {
      const result = await api.exportMediaEdit(props.item, new Uint8Array(await (await png(target)).arrayBuffer()))
      tasks.toast(t.editor.saved(result), 'ok')
      emit('saved', result)
    }
    if (copy) tasks.toast(t.editor.copied, 'ok')
    lastExported.value = state
  } catch (e) { error.value = errorMessage(e) }
  finally { target.width = 0; target.height = 0; busy.value = false }
}

function requestClose() {
  if (busy.value) return
  if (dirty.value) discard.value = true
  else emit('close')
}
function onKey(event: KeyboardEvent) {
  if (event.key === 'Tab') {
    const dialog = viewport.value?.closest('[role="dialog"]')
    if (!dialog) return
    const focusable = [...dialog.querySelectorAll<HTMLElement>('button:enabled,input:enabled,canvas[tabindex="0"]')]
      .filter((element) => element.getClientRects().length > 0)
    const active = document.activeElement
    if (focusable.length && (!dialog.contains(active) || active === (event.shiftKey ? focusable[0] : focusable[focusable.length - 1]))) {
      event.preventDefault()
      event.stopImmediatePropagation()
      const next = event.shiftKey ? focusable[focusable.length - 1] : focusable[0]
      next?.focus()
    }
    return
  }
  if (event.key === 'Escape') {
    event.preventDefault()
    event.stopImmediatePropagation()
    if (discard.value) discard.value = false
    else requestClose()
    return
  }
  const target = event.target as HTMLElement | null
  if (discard.value || target?.closest('input,textarea,select,[contenteditable]')) return
  const key = event.key.toLowerCase()
  const command = event.ctrlKey || event.metaKey
  if (command && ['z', 'y', 's', 'c'].includes(key)) {
    event.preventDefault()
    event.stopImmediatePropagation()
    if (key === 'z' && !event.shiftKey) undo()
    else if (key === 'y' || key === 'z') redo()
    else void output(key === 'c')
  } else if (event.key === 'Delete') {
    event.preventDefault()
    event.stopImmediatePropagation()
    deleteMark()
  }
}

onMounted(() => {
  window.addEventListener('keydown', onKey, true)
  viewport.value?.closest('[role="dialog"]')?.querySelector<HTMLButtonElement>('button[aria-pressed="true"]')?.focus()
  if (viewport.value) {
    observer = new ResizeObserver(([entry]) => {
      if (entry) available.value = { width: Math.max(1, entry.contentRect.width - 32), height: Math.max(1, entry.contentRect.height - 32) }
    })
    observer.observe(viewport.value)
  }
  void load()
})
onBeforeUnmount(() => {
  disposed = true
  window.removeEventListener('keydown', onKey, true)
  observer?.disconnect()
  clearInterval(keepActive)
  cancelAnimationFrame(repaint)
  original.value?.close()
  if (focusBefore?.isConnected) focusBefore.focus()
})
</script>

<template>
  <ModalDialog :title="t.editor.title" large @close="requestClose">
    <div class="flex shrink-0 flex-wrap items-center gap-1 border-b border-line p-2" role="group" :aria-label="t.editor.toolbar">
      <button v-for="entry in tools" :key="entry.kind" type="button" class="btn btn-ghost btn-icon"
        :class="tool === entry.kind ? '!bg-accent/15 !text-accent' : ''" :title="t.editor.tools[entry.kind]"
        :aria-label="t.editor.tools[entry.kind]" :aria-pressed="tool === entry.kind" @click="choose(entry.kind)">
        <component :is="entry.icon" :size="16" aria-hidden="true" />
      </button>
      <span class="mx-1 h-6 w-px bg-line" aria-hidden="true" />
      <button class="btn btn-ghost btn-icon" :aria-label="t.editor.undo" :title="`${t.editor.undo} (Ctrl+Z)`" :disabled="!previous.length || busy" @click="undo"><Undo2 :size="16" /></button>
      <button class="btn btn-ghost btn-icon" :aria-label="t.editor.redo" :title="`${t.editor.redo} (Ctrl+Y)`" :disabled="!following.length || busy" @click="redo"><Redo2 :size="16" /></button>
      <button class="btn btn-ghost btn-icon" :aria-label="t.editor.deleteMark" :title="t.editor.deleteMark" :disabled="selected === null || busy" @click="deleteMark"><Trash2 :size="16" /></button>
    </div>
    <div class="flex shrink-0 flex-wrap items-center gap-x-4 gap-y-2 border-b border-line px-3 py-2 text-[12px]">
      <label class="flex items-center gap-1.5"><span>{{ t.editor.color }}</span><input v-model="color" type="color" class="h-7 w-9 cursor-pointer" /></label>
      <label class="flex items-center gap-1.5"><span>{{ t.editor.width }}</span><input v-model.number="width" type="range" min="1" max="20" class="w-20" /><span class="w-5 tabular-nums text-muted">{{ width }}</span></label>
      <label v-if="tool === 'text'" class="flex min-w-48 flex-1 items-center gap-2"><span>{{ t.editor.text }}</span><input ref="textInput" v-model="text" class="input min-w-0" maxlength="300" :placeholder="t.editor.textHint" /></label>
      <form v-else-if="tool === 'select' && activeMark?.kind === 'text'" class="flex min-w-48 flex-1 items-center gap-2" @submit.prevent="changeText">
        <label class="flex min-w-0 flex-1 items-center gap-2"><span>{{ t.editor.text }}</span><input :key="`${selected}-${activeMark.text}`" name="text" :value="activeMark.text" required maxlength="300" class="input min-w-0" /></label>
        <button class="btn" type="submit">{{ t.common.save }}</button>
      </form>
      <button class="btn ml-auto" type="button" @click="zoom = zoom === 'fit' ? 'actual' : 'fit'" :title="t.editor.zoom">
        {{ zoom === 'fit' ? t.editor.fit : '100%' }}
      </button>
    </div>
    <div ref="viewport" class="min-h-0 flex-1 overflow-auto bg-black/30">
      <div v-if="loading" class="grid h-full place-items-center text-muted" role="status">{{ t.common.loading }}</div>
      <div v-else-if="current" class="grid min-h-full min-w-full w-max place-items-center p-4">
        <canvas
          ref="canvas" :style="canvasStyle" tabindex="0" :aria-label="t.editor.canvas"
          class="block touch-none bg-black shadow-[var(--shadow-pop)] outline-none focus-visible:ring-2 focus-visible:ring-accent"
          :class="tool === 'select' ? 'cursor-default' : 'cursor-crosshair'"
          @pointerdown="pointerDown" @pointermove="pointerMove" @pointerup="pointerUp" @pointercancel="gesture = null" @lostpointercapture="gesture = null"
        />
      </div>
    </div>
    <p v-if="error" role="alert" class="max-h-24 overflow-auto border-t border-danger/40 bg-danger/10 p-2 text-danger">{{ error }}</p>
    <template #footer>
      <p v-if="discard" class="mr-auto self-center text-warn" role="status">{{ t.editor.unsaved }}</p>
      <p v-else class="mr-auto min-w-0 self-center truncate text-muted" :title="item.fileName">{{ item.fileName }}<template v-if="current"> · {{ current.crop.width }} × {{ current.crop.height }}</template></p>
      <template v-if="discard">
        <button class="btn" @click="discard = false">{{ t.common.cancel }}</button>
        <button class="btn btn-danger" @click="emit('close')">{{ t.editor.discard }}</button>
      </template>
      <template v-else>
        <button class="btn" :disabled="!current || busy" @click="output(true)"><Copy :size="15" />{{ t.editor.copy }}</button>
        <button class="btn btn-primary" :disabled="!current || busy" @click="output(false)"><Save :size="15" />{{ t.editor.saveCopy }}</button>
      </template>
    </template>
  </ModalDialog>
</template>
