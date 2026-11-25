import type { ScreenshotTextStyle } from '../api/types'

export type Point = { x: number; y: number }
export type Bounds = { x: number; y: number; width: number; height: number }
export type DrawTool = 'pen' | 'line' | 'arrow' | 'rectangle' | 'ellipse' | 'highlight' | 'text' | 'step' | 'blur' | 'pixelate' | 'redact'
export type Mark = { kind: DrawTool; points: Point[]; color: string; width: number; text?: string; step?: number; fontSize?: number; blurRadius?: number; textStyle?: ScreenshotTextStyle }
export type TextDraft = { point: Point; value: string; index: number | null; color: string; fontSize: number; textStyle: ScreenshotTextStyle }
export type ResizeHandle = 'nw' | 'ne' | 'sw' | 'se'

export const rgbHex = (color: readonly number[]) => `#${color.slice(0, 3).map(value => value.toString(16).padStart(2, '0')).join('')}`
export const hexRgba = (color: string): [number, number, number, number] => [parseInt(color.slice(1, 3), 16), parseInt(color.slice(3, 5), 16), parseInt(color.slice(5, 7), 16), 255]
export const cssRgba = ([r, g, b, a]: readonly number[]) => `rgba(${r},${g},${b},${(a ?? 255) / 255})`
export const editorFontFamily = (family?: string) => family ? `${JSON.stringify(family)}, Arial, sans-serif` : 'Arial, sans-serif'
export const editorFont = (size: number, style?: ScreenshotTextStyle) => `${style?.italic ? 'italic ' : ''}${style?.bold ? 'bold ' : ''}${size}px ${editorFontFamily(style?.family)}`

export function boundsBetween(a: Point, b: Point): Bounds {
  return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), width: Math.abs(a.x - b.x), height: Math.abs(a.y - b.y) }
}

let measureContext: CanvasRenderingContext2D | null | undefined

function textWidth(text: string, size: number, style?: ScreenshotTextStyle): number {
  if (measureContext === undefined && typeof document !== 'undefined') {
    measureContext = document.createElement('canvas').getContext('2d')
  }
  if (!measureContext) return Array.from(text).length * size * (style?.bold ? 0.65 : 0.6)
  measureContext.font = editorFont(size, style)
  const metrics = measureContext.measureText(text)
  return Math.max(metrics.width, metrics.actualBoundingBoxRight)
}

function fontSize(mark: Mark): number {
  return mark.fontSize ?? Math.max(12, mark.width)
}

function stepRadius(mark: Mark, size: number): number {
  return Math.max(12, size * 0.86, size * String(mark.step ?? 1).length * 0.36 + 6)
}

export function markBounds(mark: Mark): Bounds {
  if (!mark.points.length) return { x: 0, y: 0, width: 0, height: 0 }
  const first = mark.points[0]!
  if (mark.kind === 'text') {
    const size = fontSize(mark)
    const lines = (mark.text || '').split('\n')
    return { x: first.x, y: first.y, width: Math.max(1, ...lines.map(line => textWidth(line, size, mark.textStyle))), height: size * (1 + (lines.length - 1) * 1.25) }
  }
  if (mark.kind === 'step') {
    const radius = stepRadius(mark, fontSize(mark))
    return { x: first.x - radius, y: first.y - radius, width: radius * 2, height: radius * 2 }
  }
  const xs = mark.points.map(point => point.x), ys = mark.points.map(point => point.y)
  const x = Math.min(...xs), y = Math.min(...ys)
  const width = Math.max(...xs) - x, height = Math.max(...ys) - y
  // Give horizontal lines and single-point strokes a usable resize box.
  return { x: x - Math.max(0, 4 - width) / 2, y: y - Math.max(0, 4 - height) / 2, width: Math.max(4, width), height: Math.max(4, height) }
}

export function hitMark(mark: Mark, point: Point, tolerance = 5): boolean {
  const padding = tolerance + Math.max(1, mark.width) / 2
  if (['pen', 'line', 'arrow', 'highlight'].includes(mark.kind)) {
    return mark.points.some((end, index) => {
      const start = mark.points[Math.max(0, index - 1)]!
      const dx = end.x - start.x, dy = end.y - start.y
      const length = dx * dx + dy * dy
      const t = length ? Math.max(0, Math.min(1, ((point.x - start.x) * dx + (point.y - start.y) * dy) / length)) : 0
      return Math.hypot(point.x - start.x - t * dx, point.y - start.y - t * dy) <= padding
    })
  }
  const bounds = markBounds(mark)
  return point.x >= bounds.x - padding && point.x <= bounds.x + bounds.width + padding && point.y >= bounds.y - padding && point.y <= bounds.y + bounds.height + padding
}

export function translateMark(mark: Mark, dx: number, dy: number): Mark {
  return { ...mark, points: mark.points.map(point => ({ x: point.x + dx, y: point.y + dy })) }
}

export function selectionHandles(mark: Mark): { corner: ResizeHandle; point: Point }[] {
  const bounds = markBounds(mark)
  return (['nw', 'ne', 'sw', 'se'] as const).map(corner => ({
    corner,
    point: { x: bounds.x + (corner[1] === 'e' ? bounds.width : 0), y: bounds.y + (corner[0] === 's' ? bounds.height : 0) },
  }))
}

export function hitResizeHandle(mark: Mark, point: Point, tolerance: number): ResizeHandle | null {
  let closest: ResizeHandle | null = null
  let distance = tolerance
  for (const handle of selectionHandles(mark)) {
    const next = Math.hypot(point.x - handle.point.x, point.y - handle.point.y)
    if (next <= distance) { closest = handle.corner; distance = next }
  }
  return closest
}

export function resizeMark(mark: Mark, corner: ResizeHandle, point: Point, limits: { width: number; height: number }): Mark {
  if (!mark.points.length || !Number.isFinite(point.x) || !Number.isFinite(point.y)) return mark
  const bounds = markBounds(mark)
  const east = corner[1] === 'e', south = corner[0] === 's'
  const anchor = { x: bounds.x + (east ? 0 : bounds.width), y: bounds.y + (south ? 0 : bounds.height) }
  const clamp = (value: number, max: number) => Math.max(0, Math.min(Math.max(0, max), value))
  const target = { x: clamp(point.x, limits.width), y: clamp(point.y, limits.height) }
  const width = Math.max(1, east ? target.x - anchor.x : anchor.x - target.x)
  const height = Math.max(1, south ? target.y - anchor.y : anchor.y - target.y)

  if (mark.kind === 'text' || mark.kind === 'step') {
    // Project the dragged corner onto the original aspect ratio to scale uniformly.
    const ratio = (width * bounds.width + height * bounds.height) / (bounds.width ** 2 + bounds.height ** 2)
    let size = Math.max(8, Math.min(256, fontSize(mark) * ratio))
    if (mark.kind === 'step' && Math.abs(ratio - 1) > 1e-6) {
      const desiredRadius = bounds.width * ratio / 2
      let low = 8, high = 256
      for (let i = 0; i < 24; i++) {
        const mid = (low + high) / 2
        if (stepRadius(mark, mid) < desiredRadius) low = mid
        else high = mid
      }
      size = (low + high) / 2
    }
    const resized = { ...mark, fontSize: size }
    const next = markBounds(resized)
    const x = east ? anchor.x : anchor.x - next.width
    const y = south ? anchor.y : anchor.y - next.height
    const origin = mark.kind === 'step' ? { x: x + next.width / 2, y: y + next.height / 2 } : { x, y }
    return { ...resized, points: mark.points.map((p, i) => i === 0 ? { x: clamp(origin.x, limits.width), y: clamp(origin.y, limits.height) } : { x: clamp(p.x, limits.width), y: clamp(p.y, limits.height) }) }
  }

  const x = east ? anchor.x : anchor.x - width
  const y = south ? anchor.y : anchor.y - height
  return {
    ...mark,
    points: mark.points.map(p => ({
      x: clamp(x + (p.x - bounds.x) / bounds.width * width, limits.width),
      y: clamp(y + (p.y - bounds.y) / bounds.height * height, limits.height),
    })),
  }
}
