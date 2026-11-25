<script setup lang="ts">
import { ArrowUpRight, Circle, Copy, Crop, Droplet, EyeOff, Grid3X3, Hash, Highlighter, Minus, MoreHorizontal, MousePointer2, Pencil, Redo2, RotateCcw, Save, Square, Trash2, Type, Undo2, X } from '@lucide/vue'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, useId, watch } from 'vue'
import * as api from '../api/commands'
import type { MediaSource, ScreenshotEditDocument, ScreenshotTextStyle } from '../api/types'
import { annotationsFor } from '../utils/screenshotAnnotations'
import { t } from '../i18n'
import { useTasksStore } from '../stores/tasks'
import { errorMessage } from '../utils/format'
import { loadScreenshotImage } from '../utils/screenshotImage'
import { boundsBetween, cssRgba, editorFont, hexRgba, hitMark, hitResizeHandle, markBounds, resizeMark, rgbHex, selectionHandles, translateMark, type Bounds, type DrawTool, type Mark, type Point, type ResizeHandle, type TextDraft } from '../utils/screenshotEditor'
import MediaActions from './MediaActions.vue'
import ModalDialog from './ModalDialog.vue'
import ScreenshotTextDialog from './ScreenshotTextDialog.vue'

type EditItem = { source: MediaSource; instanceId: string | null; fileName: string; path: string }
type Tool = 'select' | 'crop' | DrawTool
type Snapshot = { crop: Bounds; marks: Mark[] }
type Gesture = { pointer: number; start: Point; end: Point } & (
  { mode: 'draw'; mark: Mark } | { mode: 'move'; index: number; original: Mark } |
  { mode: 'resize'; index: number; original: Mark; corner: ResizeHandle } | { mode: 'crop' }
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
const annotations = annotationsFor(props.item, message => tasks.reportError(message, `${t.editor.saveFailed} ${props.item.fileName}`))
const saveError = annotations.error
const saving = annotations.saving
const editedAt = annotations.editedAt
const menu = ref<{ x: number; y: number } | null>(null)
let initialized = false
const previous = shallowRef<Snapshot[]>([])
const following = shallowRef<Snapshot[]>([])
const gesture = shallowRef<Gesture | null>(null)
const selected = ref<number | null>(null)
const tool = ref<Tool>('arrow')
const color = ref('#ff5147')
const width = ref(4)
const fontSize = ref(96)
const blurRadius = ref(10)
const manualStep = ref<number | null>(null)
const textDraft = ref<TextDraft | null>(null)
const textDefaults = ref<ScreenshotTextStyle>({ family: 'Arial', align: 'left' })
const textSize = ref(96)
const resizeHover = ref<ResizeHandle | null>(null)
const MAX_ZOOM = 3
const zoom = ref<number | 'fit'>('fit')
const viewport = ref<HTMLElement | null>(null)
const spaceHeld = ref(false)
const pan = ref<{ pointer: number; x: number; y: number; left: number; top: number } | null>(null)
const zoomHelp = ref(false)
const zoomHelpId = useId()
const helpToggle = ref<HTMLButtonElement | null>(null)
let zoomFrame = 0
let zoomGoal = 1
let zoomAnchor: Point | undefined
let pannedWithSpace = false
const available = ref({ width: 1, height: 1 })
const canvas = ref<HTMLCanvasElement | null>(null)
const error = ref('')
const loading = ref(true)
const busy = ref(false)
let observer: ResizeObserver | undefined
let keepActive: ReturnType<typeof setInterval> | undefined
let repaint = 0
let disposed = false
let previewRevision = 0
let previewRunning = false
const preview = shallowRef<ImageBitmap | null>(null)
const previewState = shallowRef<Snapshot | null>(null)
const previewPending = ref(false)
const previewAtFullResolution = ref(false)
const dragBase = shallowRef<{ image: ImageBitmap; state: Snapshot; index: number } | null>(null)
let dragBaseRevision = 0
const focusBefore = document.activeElement instanceof HTMLElement ? document.activeElement : null

const activeMark = computed(() => selected.value === null ? null : current.value?.marks[selected.value] ?? null)
const styleTool = computed(() => tool.value === 'select' ? activeMark.value?.kind : tool.value)
const shownFontSize = computed(() => activeMark.value?.fontSize ?? (activeMark.value ? Math.max(12, activeMark.value.width) : fontSize.value))
const shownBlurRadius = computed(() => activeMark.value?.blurRadius ?? (activeMark.value ? Math.max(1, activeMark.value.width / 2) : blurRadius.value))
const nextStep = computed(() => manualStep.value ?? Math.min(10000, (current.value?.marks ?? []).reduce((max, mark) => Math.max(max, mark.step ?? 0), 0) + 1))
const fitScale = computed(() => {
  const crop = current.value?.crop
  return crop ? Math.min(1, available.value.width / crop.width, available.value.height / crop.height) : 1
})
const minZoom = computed(() => Math.min(0.1, fitScale.value))
const scale = computed(() => zoom.value === 'fit' ? fitScale.value : zoom.value)
const zoomPercent = computed(() => `${Math.round(scale.value * 100)}%`)
const zoomRange = computed(() => 1000 * Math.log(scale.value / minZoom.value) / Math.log(MAX_ZOOM / minZoom.value))
const fullResolution = ref(false)
const previewReady = computed(() => !!preview.value && previewState.value === current.value)
watch([current, scale], ([state, ratio]) => {
  if (state && (ratio >= 1 || Math.max(state.crop.width, state.crop.height) * ratio > 1600)) fullResolution.value = true
}, { flush: 'sync' })
const resizeCursor = computed(() => gesture.value?.mode === 'resize' ? gesture.value.corner : resizeHover.value)
const canvasStyle = computed(() => ({
  width: `${Math.max(1, (current.value?.crop.width ?? 1) * scale.value)}px`,
  height: `${Math.max(1, (current.value?.crop.height ?? 1) * scale.value)}px`,
  cursor: resizeCursor.value ? `${resizeCursor.value}-resize` : undefined,
}))
watch([textDraft, saving, saveError], ([draft, writing, failed]) => {
  clearInterval(keepActive)
  if (draft || writing || failed) {
    const notify = () => { void api.noteUpdateActivity().catch((error: unknown) => console.warn('cannot report screenshot editing activity', error)) }
    notify()
    keepActive = setInterval(notify, 20_000)
  }
})

async function load() {
  loading.value = true
  error.value = ''
  try {
    const bitmap = await loadScreenshotImage(props.item)
    if (disposed) { bitmap.close(); return }
    original.value?.close()
    original.value = bitmap
    const saved = await annotations.load()
    if (disposed) return
    current.value = saved ? snapshotFromNative(saved.edit) : { crop: { x: 0, y: 0, width: bitmap.width, height: bitmap.height }, marks: [] }
    initialized = true
  } catch (e) {
    error.value = errorMessage(e)
  } finally { loading.value = false }
}

function snapshotFromNative(edit: ScreenshotEditDocument): Snapshot {
  return { crop: edit.crop, marks: edit.marks.map(mark => ({
    kind: mark.tool, points: mark.points,
    color: rgbHex(mark.color), width: mark.width, text: mark.text, step: mark.step,
    fontSize: mark.fontSize, blurRadius: mark.blurRadius, textStyle: mark.textStyle,
  })) }
}

function nativeEdit(state: Snapshot): ScreenshotEditDocument {
  return {
    crop: state.crop,
    marks: state.marks.map(mark => ({
      tool: mark.kind, points: mark.points,
      color: hexRgba(mark.color), width: mark.width, text: mark.text ?? '', step: mark.step ?? 0,
      fontSize: mark.fontSize, blurRadius: mark.blurRadius, textStyle: mark.textStyle,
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
      const full = fullResolution.value
      if (!state) break
      try {
        const bytes = await api.previewScreenshotEdit(props.item, nativeEdit(state), full)
        const bitmap = await createImageBitmap(new Blob([bytes], { type: 'image/png' }))
        if (disposed || revision !== previewRevision) { bitmap.close(); continue }
        preview.value?.close()
        preview.value = bitmap
        previewAtFullResolution.value = full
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
watch([current, fullResolution], ([state]) => { if (state) void updatePreview() }, { flush: 'sync' })
watch(current, state => { if (initialized && state) annotations.save(nativeEdit(state)) }, { flush: 'sync' })

watch([current, selected, fullResolution], async ([state, index, full]) => {
  const revision = ++dragBaseRevision
  dragBase.value?.image.close()
  dragBase.value = null
  if (!state || index === null || !state.marks[index]) return
  try {
    const edit = nativeEdit({ ...state, marks: state.marks.filter((_, i) => i !== index) })
    const bytes = await api.previewScreenshotEdit(props.item, edit, full)
    if (disposed || revision !== dragBaseRevision) return
    const image = await createImageBitmap(new Blob([bytes], { type: 'image/png' }))
    if (disposed || revision !== dragBaseRevision) { image.close(); return }
    dragBase.value = { image, state, index }
  } catch (error) {
    // The committed preview still works; keep the existing mark selected until the drag is applied.
    if (!disposed && revision === dragBaseRevision) console.warn('cannot prepare screenshot drag preview', error)
  }
})

function transformMark(drag: Extract<Gesture, { original: Mark }>): Mark {
  const image = original.value, mark = drag.original
  if (!image) return mark
  const dx = drag.end.x - drag.start.x, dy = drag.end.y - drag.start.y
  if (drag.mode === 'resize') {
    const handle = selectionHandles(mark).find(handle => handle.corner === drag.corner)!
    return resizeMark(mark, drag.corner, { x: handle.point.x + dx, y: handle.point.y + dy }, image)
  }
  const xs = mark.points.map(point => point.x), ys = mark.points.map(point => point.y)
  return translateMark(mark, Math.max(-Math.min(...xs), Math.min(image.width - Math.max(...xs), dx)),
    Math.max(-Math.min(...ys), Math.min(image.height - Math.max(...ys), dy)))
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
  if (mark.kind === 'text' || mark.kind === 'step') {
    const size = mark.fontSize ?? Math.max(12, mark.width)
    const bounds = markBounds(mark)
    const [r, g, b] = hexRgba(mark.color)
    const contrast = r * 299 + g * 587 + b * 114 >= 150_000 ? '#000' : '#fff'
    ctx.font = editorFont(size, mark.textStyle)
    if (mark.kind === 'step') {
      ctx.fillStyle = mark.color
      ctx.beginPath()
      ctx.arc(first.x - crop.x, first.y - crop.y, bounds.width / 2, 0, 2 * Math.PI)
      ctx.fill()
      ctx.fillStyle = contrast
      ctx.textAlign = 'center'
      ctx.textBaseline = 'middle'
      ctx.fillText(String(mark.step ?? 1), first.x - crop.x, first.y - crop.y)
    } else {
      const style = mark.textStyle
      if (style?.background) {
        ctx.fillStyle = cssRgba(style.background)
        ctx.fillRect(x, y, bounds.width, bounds.height)
      }
      ctx.textBaseline = 'top'
      ctx.strokeStyle = contrast
      ctx.fillStyle = mark.color
      ctx.lineWidth = 2
      for (const [index, line] of (mark.text ?? '').split('\n').entries()) {
        const advance = ctx.measureText(line).width
        const gap = Math.max(0, bounds.width - advance)
        const left = x + (style?.align === 'center' ? gap / 2 : style?.align === 'right' ? gap : 0)
        const top = y + index * size * 1.25
        ctx.strokeText(line, left, top)
        ctx.fillText(line, left, top)
        if (style?.underline) ctx.fillRect(left, top + size * 0.9, advance, Math.max(1, size / 16))
      }
    }
  } else if (mark.kind === 'rectangle' || mark.kind === 'blur' || mark.kind === 'pixelate') {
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
    const drag = gesture.value
    const base = dragBase.value
    const moving = (drag?.mode === 'move' || drag?.mode === 'resize') && base && base.state === state && base.index === drag.index &&
      (drag.end.x !== drag.start.x || drag.end.y !== drag.start.y)
    const image = moving ? base.image : preview.value
    const target = canvas.value
    if (!state || !image || !target || !previewReady.value) return
    if (target.width !== image.width) target.width = image.width
    if (target.height !== image.height) target.height = image.height
    const ctx = target.getContext('2d')
    if (!ctx) return
    ctx.resetTransform()
    ctx.clearRect(0, 0, target.width, target.height)
    ctx.drawImage(image, 0, 0)
    ctx.scale(image.width / state.crop.width, image.height / state.crop.height)
    if (drag?.mode === 'draw') paintDraft(ctx, drag.mark, state.crop)
    const mark = moving ? transformMark(drag) : tool.value === 'select' ? activeMark.value : null
    if (moving && mark) paintDraft(ctx, mark, state.crop)
    const bounds = drag?.mode === 'crop' ? boundsBetween(drag.start, drag.end) : mark ? markBounds(mark) : null
    if (!bounds) return
    ctx.save()
    const unit = 1 / Math.max(scale.value, 0.05)
    ctx.lineWidth = Math.max(1, unit)
    ctx.setLineDash([5 * unit, 3 * unit])
    ctx.strokeStyle = '#ffffff'
    ctx.shadowColor = '#151515'
    ctx.shadowBlur = 3
    ctx.strokeRect(bounds.x - state.crop.x, bounds.y - state.crop.y, bounds.width, bounds.height)
    if (mark) {
      ctx.setLineDash([])
      ctx.shadowBlur = 0
      ctx.fillStyle = '#fff'
      ctx.strokeStyle = '#172222'
      for (const { point } of selectionHandles(mark)) {
        const x = point.x - state.crop.x - 4 * unit, y = point.y - state.crop.y - 4 * unit
        ctx.fillRect(x, y, 8 * unit, 8 * unit)
        ctx.strokeRect(x, y, 8 * unit, 8 * unit)
      }
    }
    ctx.restore()
  })
}
watch([preview, dragBase, current, canvas, tool, gesture, selected, scale], queuePaint, { flush: 'post' })

function commit(next: Snapshot): boolean {
  if (!current.value) return false
  if (next.marks.length > 128 || next.marks.reduce((sum, mark) => sum + mark.points.length, 0) > 8192 || next.marks.some(mark => new TextEncoder().encode(mark.text ?? '').length > 4096)) {
    tasks.reportError(t.editor.limitReached, t.editor.title)
    return false
  }
  previous.value = [...previous.value, current.value].slice(-MAX_HISTORY)
  current.value = next
  following.value = []
  return true
}
function undo() {
  const before = previous.value[previous.value.length - 1]
  if (!before || !current.value || busy.value || textDraft.value) return
  following.value = [...following.value, current.value]
  previous.value = previous.value.slice(0, -1)
  current.value = before
  selected.value = null
  gesture.value = null
}
function redo() {
  const after = following.value[following.value.length - 1]
  if (!after || !current.value || busy.value || textDraft.value) return
  previous.value = [...previous.value, current.value].slice(-MAX_HISTORY)
  following.value = following.value.slice(0, -1)
  current.value = after
  selected.value = null
  gesture.value = null
}
function choose(kind: Tool) {
  if (textDraft.value) applyText()
  tool.value = kind
  resizeHover.value = null
  if (kind !== 'select') selected.value = null
}

function setZoom(value: number | 'fit', anchor?: Point) {
  const target = canvas.value, view = viewport.value
  if (value === zoom.value) return
  if (!target || !view) { zoom.value = value; return }
  const rect = target.getBoundingClientRect(), windowRect = view.getBoundingClientRect()
  const centre = anchor ?? { x: windowRect.left + windowRect.width / 2, y: windowRect.top + windowRect.height / 2 }
  const x = Math.max(0, Math.min(1, (centre.x - rect.left) / rect.width))
  const y = Math.max(0, Math.min(1, (centre.y - rect.top) / rect.height))
  zoom.value = value
  void nextTick(() => {
    const next = target.getBoundingClientRect()
    view.scrollLeft += next.left + x * next.width - centre.x
    view.scrollTop += next.top + y * next.height - centre.y
  })
}
function stopWheelZoom() {
  cancelAnimationFrame(zoomFrame)
  zoomFrame = 0
}
function resetView() {
  stopWheelZoom()
  zoom.value = 'fit'
  void nextTick(() => viewport.value?.scrollTo({ left: 0, top: 0 }))
}
function changeZoom(event: Event) {
  stopWheelZoom()
  const position = (event.currentTarget as HTMLInputElement).valueAsNumber
  setZoom(minZoom.value * (MAX_ZOOM / minZoom.value) ** (position / 1000))
}
function wheelZoom(event: WheelEvent) {
  if (!event.ctrlKey && !event.metaKey) return
  event.preventDefault()
  if (!current.value || gesture.value || pan.value || textDraft.value || !event.deltaY) return
  const unit = event.deltaMode === WheelEvent.DOM_DELTA_LINE ? 16 : event.deltaMode === WheelEvent.DOM_DELTA_PAGE ? viewport.value?.clientHeight ?? 400 : 1
  const previousGoal = zoomFrame ? zoomGoal : scale.value
  zoomGoal = Math.min(MAX_ZOOM, Math.max(minZoom.value, previousGoal * Math.exp(-event.deltaY * unit * 0.0016)))
  zoomAnchor = { x: event.clientX, y: event.clientY }
  if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) { setZoom(zoomGoal, zoomAnchor); return }
  if (zoomFrame) return
  let last = performance.now()
  function frame(now: number) {
    const distance = Math.log(zoomGoal / scale.value)
    if (Math.abs(distance) < 0.003) {
      setZoom(zoomGoal, zoomAnchor)
      zoomFrame = 0
      return
    }
    const fraction = 1 - Math.exp(-Math.max(1, now - last) / 40)
    last = now
    setZoom(scale.value * Math.exp(distance * fraction), zoomAnchor)
    zoomFrame = requestAnimationFrame(frame)
  }
  zoomFrame = requestAnimationFrame(frame)
}

function startPan(event: PointerEvent) {
  const view = viewport.value
  if (!spaceHeld.value || !view || event.button !== 0 || !event.isPrimary || gesture.value || textDraft.value) return
  event.preventDefault()
  event.stopPropagation()
  stopWheelZoom()
  pannedWithSpace = true
  pan.value = { pointer: event.pointerId, x: event.clientX, y: event.clientY, left: view.scrollLeft, top: view.scrollTop }
  view.setPointerCapture(event.pointerId)
}
function movePan(event: PointerEvent) {
  const view = viewport.value, drag = pan.value
  if (!view || !drag || drag.pointer !== event.pointerId) return
  event.preventDefault()
  event.stopPropagation()
  view.scrollLeft = drag.left - (event.clientX - drag.x)
  view.scrollTop = drag.top - (event.clientY - drag.y)
}
function endPan(event: PointerEvent) {
  if (pan.value?.pointer !== event.pointerId) return
  event.stopPropagation()
  pan.value = null
}
function releaseSpace() { spaceHeld.value = false; pan.value = null }
function onKeyUp(event: KeyboardEvent) {
  if (event.code !== 'Space') return
  if (pannedWithSpace) { event.preventDefault(); event.stopImmediatePropagation() }
  pannedWithSpace = false
  releaseSpace()
}

function pointAt(event: MouseEvent): Point | null {
  const crop = current.value?.crop
  const rect = canvas.value?.getBoundingClientRect()
  if (!crop || !rect || !rect.width || !rect.height) return null
  const clamp = (value: number, max: number) => Math.max(0, Math.min(max, value))
  return {
    x: crop.x + clamp((event.clientX - rect.left) * crop.width / rect.width, crop.width),
    y: crop.y + clamp((event.clientY - rect.top) * crop.height / rect.height, crop.height),
  }
}
function startText(point: Point, index: number | null = null) {
  const mark = index === null ? null : current.value?.marks[index]
  textDraft.value = {
    point, index, value: mark?.text ?? '', color: mark?.color ?? color.value,
    fontSize: mark ? mark.fontSize ?? Math.max(12, mark.width) : textSize.value,
    textStyle: { ...(mark ? mark.textStyle : textDefaults.value) },
  }
}
function closeText() {
  textDraft.value = null
  canvas.value?.focus({ preventScroll: true })
}
function applyText() {
  const draft = textDraft.value, state = current.value
  if (!draft || !state) return
  if (draft.value.trim()) {
    const patch = { text: draft.value, color: draft.color, fontSize: draft.fontSize, textStyle: { ...draft.textStyle } }
    const marks = draft.index === null
      ? [...state.marks, { kind: 'text' as const, points: [draft.point], width: width.value, ...patch }]
      : state.marks.map((mark, index) => index === draft.index ? { ...mark, ...patch } : mark)
    if (!commit({ ...state, marks })) return
    textSize.value = draft.fontSize
    textDefaults.value = patch.textStyle
  }
  closeText()
}
function editTextAt(event: MouseEvent) {
  if (tool.value !== 'select' || !current.value || busy.value || textDraft.value) return
  const p = pointAt(event)
  if (!p) return
  const marks = current.value.marks
  let index = marks.length - 1
  while (index >= 0 && !hitMark(marks[index]!, p, 5 / scale.value)) index--
  const mark = marks[index]
  if (mark?.kind === 'text' && mark.points[0]) {
    selected.value = index
    startText(mark.points[0], index)
  }
}
function pointerDown(event: PointerEvent) {
  if (event.button !== 0 || !event.isPrimary || !current.value || busy.value || !previewReady.value || gesture.value) return
  if (textDraft.value) return
  stopWheelZoom()
  const point = pointAt(event)
  if (!point) return
  const state = current.value
  const kind = tool.value
  if (kind !== 'select' && kind !== 'crop' && (state.marks.length >= 128 || state.marks.reduce((sum, mark) => sum + mark.points.length, 0) >= 8192)) {
    tasks.reportError(t.editor.limitReached, t.editor.title)
    return
  }
  if (kind === 'text') { startText(point); return }
  canvas.value?.focus({ preventScroll: true })
  if (kind === 'step') {
    const step = nextStep.value
    const mark: Mark = { kind, points: [point], color: color.value, width: width.value, fontSize: fontSize.value, step }
    commit({ ...state, marks: [...state.marks, mark] })
    if (manualStep.value !== null) manualStep.value = Math.min(10000, step + 1)
    return
  }
  const start = { pointer: event.pointerId, start: point, end: point }
  if (kind === 'select') {
    const active = activeMark.value, activeIndex = selected.value
    const corner = active && hitResizeHandle(active, point, 8 / scale.value)
    if (corner && active && activeIndex !== null) {
      gesture.value = { ...start, mode: 'resize', index: activeIndex, original: active, corner }
    } else {
      let index = state.marks.length - 1
      const tolerance = Math.max(4, 6 / scale.value)
      while (index >= 0 && !hitMark(state.marks[index]!, point, tolerance)) index--
      selected.value = index < 0 ? null : index
      if (index < 0) return
      gesture.value = { ...start, mode: 'move', index, original: state.marks[index]! }
    }
  } else if (kind === 'crop') {
    gesture.value = { ...start, mode: 'crop' }
  } else {
    gesture.value = { ...start, mode: 'draw', mark: { kind, points: [point], color: kind === 'redact' ? '#000000' : color.value, width: width.value,
      ...(kind === 'blur' ? { blurRadius: blurRadius.value } : {}) } }
  }
  canvas.value?.setPointerCapture(event.pointerId)
}
function pointerMove(event: PointerEvent) {
  const drag = gesture.value
  const end = pointAt(event)
  if (!drag) {
    resizeHover.value = end && tool.value === 'select' && activeMark.value ? hitResizeHandle(activeMark.value, end, 8 / scale.value) : null
    return
  }
  if (drag.pointer !== event.pointerId || !end) return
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
  } else if ((drag.mode === 'move' || drag.mode === 'resize') && Math.hypot(dx, dy) >= 1) {
    const transformed = transformMark(drag)
    commit({ ...state, marks: state.marks.map((mark, i) => i === drag.index ? transformed : mark) })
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
  if (index === null || !current.value || busy.value || textDraft.value) return
  commit({ ...current.value, marks: current.value.marks.filter((_, i) => i !== index) })
  selected.value = null
}
function updateSelected(patch: Partial<Pick<Mark, 'fontSize' | 'blurRadius' | 'step'>>) {
  const state = current.value, index = selected.value
  if (!state || index === null || busy.value || gesture.value) return
  commit({ ...state, marks: state.marks.map((mark, i) => i === index ? { ...mark, ...patch } : mark) })
}
function readNumber(event: Event, min: number, max: number, fallback: number) {
  const value = (event.currentTarget as HTMLInputElement).valueAsNumber
  return Number.isFinite(value) ? Math.min(max, Math.max(min, Math.round(value))) : fallback
}
function changeFontSize(event: Event) {
  const value = readNumber(event, 8, 256, shownFontSize.value)
  fontSize.value = value
  if (activeMark.value?.kind === 'text' || activeMark.value?.kind === 'step') updateSelected({ fontSize: value })
}
function changeBlurRadius(event: Event) {
  const value = readNumber(event, 1, 40, shownBlurRadius.value)
  blurRadius.value = value
  if (activeMark.value?.kind === 'blur') updateSelected({ blurRadius: value })
}
function changeStep(event: Event) {
  const value = readNumber(event, 1, 10000, activeMark.value?.step ?? nextStep.value)
  if (activeMark.value?.kind === 'step') updateSelected({ step: value })
  else manualStep.value = value
}

async function output(copy: boolean) {
  const state = current.value
  if (!state || busy.value || gesture.value || textDraft.value || previewPending.value || !previewReady.value) return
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
  } catch (e) { error.value = errorMessage(e) }
  finally { busy.value = false }
}

function requestClose() { emit('close') }
defineExpose({ confirmChange: (action: () => void) => action() })
function openMenu(event: MouseEvent) {
  const rect = (event.currentTarget as HTMLElement).getBoundingClientRect()
  menu.value = { x: rect.left, y: rect.bottom }
}
function onKey(event: KeyboardEvent) {
  if (textDraft.value) return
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
    if (menu.value) menu.value = null
    else if (zoomHelp.value) { zoomHelp.value = false; helpToggle.value?.focus({ preventScroll: true }) }
    else if (gesture.value) gesture.value = null
    else requestClose()
    return
  }
  const target = event.target instanceof Element ? event.target : null
  if (event.isComposing || target?.closest('input:not([type="range"]):not([type="color"]),textarea,select,[contenteditable]:not([contenteditable="false"])')) return
  if (event.code === 'Space' && !event.ctrlKey && !event.metaKey && !event.altKey &&
      (target === canvas.value || target === viewport.value || target === document.body ||
        (target instanceof HTMLButtonElement && viewport.value?.parentElement?.contains(target)))) {
    if (!(target instanceof HTMLButtonElement)) event.preventDefault()
    spaceHeld.value = true
    return
  }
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
  } else if ((event.key === 'Delete' || event.key === 'Backspace') && selected.value !== null && !textDraft.value) {
    event.preventDefault()
    event.stopImmediatePropagation()
    deleteMark()
  }
}

onMounted(() => {
  window.addEventListener('keydown', onKey, true)
  window.addEventListener('keyup', onKeyUp, true)
  window.addEventListener('blur', releaseSpace)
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
  if (textDraft.value) applyText()
  disposed = true
  window.removeEventListener('keydown', onKey, true)
  window.removeEventListener('keyup', onKeyUp, true)
  window.removeEventListener('blur', releaseSpace)
  observer?.disconnect()
  clearInterval(keepActive)
  cancelAnimationFrame(repaint)
  stopWheelZoom()
  original.value?.close()
  preview.value?.close()
  dragBase.value?.image.close()
  if (focusBefore?.isConnected) focusBefore.focus()
})
</script>

<template>
  <component :is="inline ? 'div' : ModalDialog" :title="t.editor.title" :large="!inline" class="flex min-h-0 flex-1 flex-col" @close="requestClose">
    <header class="flex flex-wrap items-center gap-2 border-b border-line px-3 py-2">
      <span class="min-w-0 flex-1 truncate font-semibold" :title="item.fileName">{{ item.fileName }}</span>
      <span v-if="editedAt" class="text-xs text-muted">{{ t.editor.lastEdited(new Date(editedAt).toLocaleString()) }}</span>
      <button class="btn btn-primary" :disabled="!current || busy || !!gesture || !!textDraft || previewPending || !previewReady" @click="output(true)"><Copy :size="15" />{{ t.editor.copy }}</button>
      <button class="btn" :disabled="!current || busy || !!gesture || !!textDraft || previewPending || !previewReady" @click="output(false)"><Save :size="15" />{{ t.editor.exportPng }}</button>
      <button class="btn btn-icon" type="button" :aria-label="t.mediaMenu.file" :title="t.mediaMenu.file" @click="openMenu"><MoreHorizontal :size="16" /></button>
      <MediaActions v-if="menu" in-editor :item="item" :x="menu.x" :y="menu.y" :shared="shared || item.instanceId === null" :protect-original="busy || saving || !!gesture || !!textDraft || !!saveError" @close="menu = null" @changed="emit('changed')" />
      <button v-if="inline" class="btn btn-icon" type="button" :aria-label="t.common.close" :title="t.common.close" @click="requestClose"><X :size="16" /></button>
    </header>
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
      <label v-if="styleTool !== 'text'" class="flex items-center gap-1.5"><span>{{ t.editor.color }}</span><input v-model="color" type="color" class="h-7 w-9 cursor-pointer" /></label>
      <template v-if="styleTool === 'text'">
        <button v-if="activeMark?.kind === 'text' && selected !== null && activeMark.points[0]" class="btn" @click="startText(activeMark.points[0], selected)">{{ t.editor.editText }}</button>
        <span v-else class="text-muted">{{ t.editor.textHint }}</span>
      </template>
      <template v-else-if="styleTool === 'step'">
        <label class="flex items-center gap-1.5"><span>{{ t.editor.stepSize }}</span><input :value="shownFontSize" type="number" min="8" max="256" class="input w-20" @change="changeFontSize" /> px</label>
        <label class="flex items-center gap-1.5"><span>{{ t.editor.stepNumber }}</span><input :value="activeMark?.step ?? nextStep" type="number" min="1" max="10000" class="input w-24" @change="changeStep" /></label>
      </template>
      <label v-else-if="styleTool === 'blur'" class="flex items-center gap-1.5"><span>{{ t.editor.blurRadius }}</span><input :value="shownBlurRadius" type="range" min="1" max="40" class="w-28" @change="changeBlurRadius" /><span class="tabular-nums text-muted">{{ shownBlurRadius }} px</span></label>
      <label v-else class="flex items-center gap-1.5"><span>{{ t.editor.width }}</span><input v-model.number="width" type="range" min="1" max="20" class="w-20" /><span class="w-5 tabular-nums text-muted">{{ width }}</span></label>
      <div class="ml-auto flex flex-wrap items-center gap-2" role="group" :aria-label="t.editor.zoom">
        <input type="range" min="0" max="1000" step="1" :value="Math.round(zoomRange)" :aria-label="t.editor.zoom" :aria-valuetext="zoomPercent" class="w-24 accent-accent sm:w-32" :disabled="!current || !!gesture || !!textDraft" @input="changeZoom" />
        <span class="w-10 text-right tabular-nums text-muted" aria-hidden="true">{{ zoomPercent }}</span>
        <button class="btn" type="button" :disabled="!current || !!gesture || !!textDraft || zoom === 'fit'" :title="t.editor.resetViewHint" @click="resetView"><RotateCcw :size="14" />{{ t.editor.resetView }}</button>
        <button ref="helpToggle" class="btn btn-icon font-semibold" type="button" :aria-label="t.editor.zoomHelp" :aria-controls="zoomHelpId" :aria-expanded="zoomHelp" @click="zoomHelp = !zoomHelp">?</button>
      </div>
    </div>
    <section v-show="zoomHelp" :id="zoomHelpId" :aria-label="t.editor.zoomHelp" class="shrink-0 border-b border-line bg-raised px-3 py-2.5 text-[12px]">
      <dl class="ml-auto grid w-fit max-w-full gap-x-5 gap-y-1.5 sm:grid-cols-3">
        <div v-for="hint in [{ keys: ['Ctrl', t.editor.wheelKey], label: t.editor.zoomAtPointer }, { keys: [t.editor.wheelKey], label: t.editor.scrollImage }, { keys: [t.editor.spaceKey], label: t.editor.panImage }]" :key="hint.label" class="flex flex-wrap items-center gap-1.5">
          <dt class="flex items-center gap-1"><kbd v-for="key in hint.keys" :key="key" class="rounded border border-line bg-surface px-1.5 py-0.5 font-mono text-[11px] font-semibold">{{ key }}</kbd></dt>
          <dd class="text-muted">{{ hint.label }}</dd>
        </div>
      </dl>
    </section>
    <div ref="viewport" class="min-h-0 overflow-auto bg-black/30" :class="inline ? 'h-[clamp(240px,56vh,720px)] flex-none' : 'flex-1'" @wheel="wheelZoom"
      @pointerdown.capture="startPan" @pointermove.capture="movePan" @pointerup.capture="endPan" @pointercancel.capture="endPan" @lostpointercapture.capture="endPan">
      <div v-if="loading" class="grid h-full place-items-center text-muted" role="status">{{ t.common.loading }}</div>
      <div v-if="!loading && previewPending && (!preview || previewAtFullResolution !== fullResolution)" class="pointer-events-none sticky top-0 left-0 z-20 h-0">
        <p role="status" class="pt-3 text-center text-muted">{{ fullResolution ? t.editor.fullPreview : t.common.loading }}</p>
      </div>
      <div v-if="current" class="grid min-h-full min-w-full w-max place-items-center p-4">
        <div class="relative">
          <canvas
            ref="canvas" :style="canvasStyle" tabindex="0" :aria-label="t.editor.canvas"
            class="block touch-none bg-black shadow-[var(--shadow-pop)] outline-none focus-visible:ring-2 focus-visible:ring-accent"
            :class="[spaceHeld ? (pan ? 'cursor-grabbing' : 'cursor-grab') : tool === 'select' ? 'cursor-default' : 'cursor-crosshair', { '[image-rendering:pixelated]': previewAtFullResolution && scale > 1 }]"
            @pointerdown="pointerDown" @pointermove="pointerMove" @pointerup="pointerUp" @pointerleave="resizeHover = null"
            @pointercancel="gesture = null" @lostpointercapture="gesture = null" @dblclick="editTextAt"
          />
        </div>
      </div>
    </div>
    <ScreenshotTextDialog v-if="textDraft" v-model="textDraft" @apply="applyText" @cancel="closeText" />
    <div v-if="error" role="alert" class="max-h-24 overflow-auto border-t border-danger/40 bg-danger/10 p-2 text-danger">{{ error }} <button v-if="!current && !loading" class="btn" @click="load">{{ t.gallery.retry }}</button></div>
    <div v-if="saveError" role="alert" class="flex flex-wrap items-center gap-2 border-t border-danger/40 bg-danger/10 p-2 text-danger">
      <span>{{ t.editor.saveFailed }} {{ saveError }}</span><button class="btn" @click="annotations.retry()">{{ t.gallery.retry }}</button>
    </div>
  </component>
</template>
