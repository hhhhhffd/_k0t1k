export type Point = { x: number; y: number }
export type Bounds = { x: number; y: number; width: number; height: number }
export type DrawTool = 'pen' | 'line' | 'arrow' | 'rectangle' | 'ellipse' | 'highlight' | 'text' | 'step' | 'blur' | 'pixelate' | 'redact'
export type Mark = { kind: DrawTool; points: Point[]; color: string; width: number; text?: string; step?: number }

export function boundsBetween(a: Point, b: Point): Bounds {
  return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), width: Math.abs(a.x - b.x), height: Math.abs(a.y - b.y) }
}

export function markBounds(mark: Mark): Bounds {
  if (!mark.points.length) return { x: 0, y: 0, width: 0, height: 0 }
  const first = mark.points[0]!
  if (mark.kind === 'text') {
    const size = Math.max(16, mark.width * 5)
    return { x: first.x, y: first.y, width: (mark.text || '').length * size, height: size * 1.2 }
  }
  if (mark.kind === 'step') {
    const radius = Math.max(12, mark.width * 3)
    return { x: first.x - radius, y: first.y - radius, width: radius * 2, height: radius * 2 }
  }
  const xs = mark.points.map(point => point.x), ys = mark.points.map(point => point.y)
  const x = Math.min(...xs), y = Math.min(...ys)
  return { x, y, width: Math.max(...xs) - x, height: Math.max(...ys) - y }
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
