<script setup lang="ts">
import { ArrowUpRight, Circle, Copy, Crop, Droplet, EyeOff, Grid3X3, Hash, Highlighter, Minus, MousePointer2, Pencil, Redo2, Save, Square, Trash2, Type, Undo2 } from '@lucide/vue'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { onBeforeRouteLeave } from 'vue-router'
import * as api from '../api/commands'
import type { MediaSource } from '../api/types'
import { t } from '../i18n'
import { useTasksStore } from '../stores/tasks'
import { errorMessage } from '../utils/format'
import { loadScreenshotImage } from '../utils/screenshotImage'
import { boundsBetween, hitMark, markBounds, translateMark, type Bounds, type DrawTool, type Mark, type Point } from '../utils/screenshotEditor'
import MediaActions from './MediaActions.vue'
import ModalDialog from './ModalDialog.vue'

type EditItem = { source: MediaSource; instanceId: string | null; fileName: string; path: string }
type Tool = 'select' | 'crop' | DrawTool
type Snapshot = { crop: Bounds; marks: Mark[] }
type Gesture = { pointer: number; start: Point; end: Point } & (
  { mode: 'draw'; mark: Mark } | { mode: 'move'; index: number; original: Mark } | { mode: 'crop' }
)

const props = defineProps<{ item: EditItem; inline?: boolean; shared?: boolean }>()
const emit = defineEmits<{ close: []; saved: [fileName: string]; changed: [] }>()
const tasks = useTasksStore()
const tools = [
  { kind: 'select', icon: MousePointer2 }, { kind: 'crop', icon: Crop },
  { kind: 'arrow', icon: ArrowUpRight }, { kind: 'line', icon: Minus }, { kind: 'pen', icon: Pencil },
  { kind: 'rectangle', icon: Square }, { kind: 'ellipse', icon: Circle },
  { kind: 'text', icon: Type }, { kind: 'step', icon: Hash }, { kind: 'highlight', icon: Highlighter },
  { kind: 'blur', icon: Droplet }, { kind: 'pixelate', icon: Grid3X3 }, { kind: 'redact', icon: EyeOff },
] as const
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
let discardAction: (() => void) | null = null
const textInput = ref<HTMLInputElement | null>(null)
let observer: ResizeObserver | undefined
let keepActive: ReturnType<typeof setInterval> | undefined
let repaint = 0
let disposed = false
let previewRevision = 0
let previewRunning = false
const preview = shallowRef<ImageBitmap | null>(null)
const previewState = shallowRef<Snapshot | null>(null)
const previewPending = ref(false)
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
    const bitmap = await loadScreenshotImage(props.item)
    if (disposed) { bitmap.close(); return }
    original.value = bitmap
    const start = { crop: { x: 0, y: 0, width: bitmap.width, height: bitmap.height }, marks: [] }
    current.value = start
    lastExported.value = start
  } catch (e) {
    error.value = errorMessage(e)
  } finally { loading.value = false }
}

function nativeEdit(state: Snapshot) {
  return {
    crop: state.crop,
    marks: state.marks.map(mark => ({
      tool: mark.kind, points: mark.points,
      color: [1, 3, 5].map(offset => parseInt(mark.color.slice(offset, offset + 2), 16)).concat(255) as [number, number, number, number],
      width: mark.width, text: mark.text ?? '', step: mark.step ?? 0,
    })),
  }
}

async function updatePreview() {
  previewRevision++
  previewPending.value = true
  if (previewRunning) return
  previewRunning = true
  try {
    while (!disposed) {
      const revision = previewRevision
      const state = current.value
      if (!state) break
      try {
        const bytes = await api.previewScreenshotEdit(props.item, nativeEdit(state))
        const bitmap = await createImageBitmap(new Blob([bytes], { type: 'image/png' }))
        if (disposed || revision !== previewRevision) { bitmap.close(); continue }
        preview.value?.close()
        preview.value = bitmap
        previewState.value = state
        error.value = ''
      } catch (e) {
        if (revision !== previewRevision) continue
        error.value = errorMessage(e)
      }
      if (revision === previewRevision) break
    }
  } finally {
    previewRunning = false
    previewPending.value = false
  }
}
watch(current, state => { if (state) void updatePreview() }, { flush: 'sync' })

function draftMarks(state: Snapshot) {
  const drag = gesture.value
  if (drag?.mode === 'draw') return [...state.marks, drag.mark]
  if (drag?.mode === 'move') {
    return state.marks.map((mark, i) => i === drag.index ? translateMark(drag.original, drag.end.x - drag.start.x, drag.end.y - drag.start.y) : mark)
  }
  return state.marks
}

// Feedback while dragging; the committed shape is still rendered by Rust.
function paintDraft(ctx: CanvasRenderingContext2D, mark: Mark, crop: Bounds) {
  const first = mark.points[0]
  const last = mark.points[mark.points.length - 1]
  if (!first || !last) return
  const box = boundsBetween(first, last)
  const x = box.x - crop.x, y = box.y - crop.y
  ctx.save()
  ctx.strokeStyle = mark.color
  ctx.lineWidth = Math.max(1, mark.width)
  ctx.lineCap = 'round'
  ctx.lineJoin = 'round'
  if (mark.kind === 'rectangle' || mark.kind === 'blur' || mark.kind === 'pixelate') {
    if (mark.kind !== 'rectangle') ctx.setLineDash([6, 4])
    ctx.strokeRect(x, y, box.width, box.height)
  } else if (mark.kind === 'ellipse') {
    ctx.beginPath()
    ctx.ellipse(x + box.width / 2, y + box.height / 2, box.width / 2, box.height / 2, 0, 0, Math.PI * 2)
    ctx.stroke()
  } else if (mark.kind === 'redact') {
    ctx.fillStyle = '#000000'
    ctx.fillRect(x, y, box.width, box.height)
  } else {
    if (mark.kind === 'highlight') ctx.globalAlpha = 96 / 255
    ctx.beginPath()
    ctx.moveTo(first.x - crop.x, first.y - crop.y)
    for (const point of mark.points.slice(1)) ctx.lineTo(point.x - crop.x, point.y - crop.y)
    if (mark.kind === 'arrow' && (last.x !== first.x || last.y !== first.y)) {
      const angle = Math.atan2(last.y - first.y, last.x - first.x)
      const size = Math.max(12, mark.width * 4)
      for (const offset of [-0.55, 0.55]) {
        ctx.moveTo(last.x - crop.x, last.y - crop.y)
        ctx.lineTo(last.x - crop.x - size * Math.cos(angle + offset), last.y - crop.y - size * Math.sin(angle + offset))
      }
    }
    ctx.stroke()
  }
  ctx.restore()
}

function queuePaint() {
  if (repaint) return
  repaint = requestAnimationFrame(() => {
    repaint = 0
    const state = current.value
    const image = preview.value
    const target = canvas.value
    if (!state || !image || !target || previewState.value !== state) return
    if (target.width !== image.width) target.width = image.width
    if (target.height !== image.height) target.height = image.height
    const ctx = target.getContext('2d')
    if (!ctx) return
    ctx.resetTransform()
    ctx.clearRect(0, 0, target.width, target.height)
    ctx.drawImage(image, 0, 0)
    ctx.scale(image.width / state.crop.width, image.height / state.crop.height)
    const marks = draftMarks(state)
    const drag = gesture.value
    if (drag?.mode === 'draw') paintDraft(ctx, drag.mark, state.crop)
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
watch([preview, current, canvas, tool, gesture, selected, scale], queuePaint, { flush: 'post' })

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
  if (event.button !== 0 || !event.isPrimary || !current.value || busy.value || previewState.value !== current.value || gesture.value) return
  const point = pointAt(event)
  if (!point) return
  const state = current.value
  const kind = tool.value
  cancelDiscard()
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
  } else if (drag.mode === 'move' && Math.hypot(dx, dy) >= 1 && original.value) {
    const xs = drag.original.points.map(point => point.x)
    const ys = drag.original.points.map(point => point.y)
    const safeX = Math.max(-Math.min(...xs), Math.min(original.value.width - Math.max(...xs), dx))
    const safeY = Math.max(-Math.min(...ys), Math.min(original.value.height - Math.max(...ys), dy))
    commit({ ...state, marks: state.marks.map((mark,i) => i === drag.index ? translateMark(mark, safeX, safeY) : mark) })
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

async function output(copy: boolean) {
  const state = current.value
  if (!state || busy.value || gesture.value || previewPending.value || previewState.value !== state) return
  busy.value = true
  error.value = ''
  try {
    if (copy) {
      await api.copyScreenshotEdit(props.item, nativeEdit(state))
      tasks.toast(t.editor.copied, 'ok')
    } else {
      const result = await api.saveScreenshotEdit(props.item, nativeEdit(state))
      tasks.toast(t.editor.saved(result), 'ok')
      emit('saved', result)
    }
    lastExported.value = state
  } catch (e) { error.value = errorMessage(e) }
  finally { busy.value = false }
}

function confirmChange(action: () => void) {
  if (busy.value || gesture.value) return
  if (!dirty.value) { action(); return }
  discardAction = action
  discard.value = true
}
function cancelDiscard() {
  discardAction = null
  discard.value = false
}
function acceptDiscard() {
  const action = discardAction
  cancelDiscard()
  action?.()
}
function requestClose() { confirmChange(() => emit('close')) }
defineExpose({ confirmChange })
onBeforeRouteLeave(() => {
  if (!busy.value && !dirty.value) return true
  requestClose()
  return false
})
function onKey(event: KeyboardEvent) {
  const modal = document.querySelector('[role="dialog"][aria-modal="true"]')
  if (modal && !modal.contains(viewport.value)) return
  if (event.key === 'Tab') {
    if (props.inline) return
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
    if (gesture.value) gesture.value = null
    else if (discard.value) cancelDiscard()
    else requestClose()
    return
  }
  const target = event.target instanceof Element ? event.target : null
  if (discard.value || event.isComposing || target?.closest('input:not([type="range"]):not([type="color"]),textarea,select,[contenteditable]:not([contenteditable="false"])')) return
  const shortcuts = ['z', 'y', 's', 'c']
  const logicalKey = event.key.toLowerCase()
  // Non-Latin layouts change `key` (for example Z becomes Я), but not the physical code.
  const key = shortcuts.includes(logicalKey) ? logicalKey : /^Key[ZYSC]$/.test(event.code) ? event.code.slice(3).toLowerCase() : ''
  const command = (event.ctrlKey || event.metaKey) && !event.altKey
  if (command && shortcuts.includes(key)) {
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
  preview.value?.close()
  if (focusBefore?.isConnected) focusBefore.focus()
})
</script>

<template>
  <component :is="inline ? 'div' : ModalDialog" :title="t.editor.title" :large="!inline" class="flex min-h-0 flex-1 flex-col" @close="requestClose">
    <header v-if="inline" class="flex items-center justify-between border-b border-line px-3 py-2">
      <h2 class="font-semibold">{{ t.editor.title }}</h2>
      <button class="btn btn-ghost" type="button" @click="requestClose">{{ t.common.close }}</button>
    </header>
    <div class="shrink-0 border-b border-line px-3 py-2">
      <MediaActions inline :item="item" :shared="shared || item.instanceId === null" :protect-original="dirty || busy || !!gesture" @changed="emit('changed')" />
    </div>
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
    <div ref="viewport" class="min-h-0 overflow-auto bg-black/30" :class="inline ? 'h-[clamp(240px,56vh,720px)] flex-none' : 'flex-1'">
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
    <footer class="flex shrink-0 flex-wrap justify-end gap-2 border-t border-line px-4 py-3">
      <p v-if="discard" class="mr-auto self-center text-warn" role="status">{{ t.editor.unsaved }}</p>
      <p v-else class="mr-auto min-w-0 self-center truncate text-muted" :title="item.fileName">{{ item.fileName }}<template v-if="current"> · {{ current.crop.width }} × {{ current.crop.height }}</template></p>
      <template v-if="discard">
        <button class="btn" @click="cancelDiscard">{{ t.common.cancel }}</button>
        <button class="btn btn-danger" @click="acceptDiscard">{{ t.editor.discard }}</button>
      </template>
      <template v-else>
        <button class="btn" :disabled="!current || busy || !!gesture || previewPending || previewState !== current" @click="output(true)"><Copy :size="15" />{{ t.editor.copy }}</button>
        <button class="btn btn-primary" :disabled="!current || busy || !!gesture || previewPending || previewState !== current" @click="output(false)"><Save :size="15" />{{ t.editor.saveCopy }}</button>
      </template>
    </footer>
  </component>
</template>
