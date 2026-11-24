export type Point = { x: number; y: number }
export type Bounds = { x: number; y: number; width: number; height: number }
export type DrawTool = 'pen' | 'line' | 'arrow' | 'rectangle' | 'ellipse' | 'highlight' | 'text' | 'step' | 'blur' | 'pixelate' | 'redact'
export type Mark = { kind: DrawTool; points: Point[]; color: string; width: number; text?: string; step?: number }

export function boundsBetween(a: Point, b: Point): Bounds {
  return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), width: Math.abs(a.x - b.x), height: Math.abs(a.y - b.y) }
}

function textSize(mark: Mark): number {
  return Math.max(16, mark.width * 5)
}

export function markBounds(mark: Mark): Bounds {
  if (!mark.points.length) return { x: 0, y: 0, width: 0, height: 0 }
  const first = mark.points[0]
  if (mark.kind === 'text') {
    const size = textSize(mark)
    const lines = (mark.text || '').split('\n')
    return { x: first.x, y: first.y, width: Math.max(...lines.map(line => line.length)) * size, height: lines.length * size * 1.2 }
  }
  if (mark.kind === 'step') {
    const radius = Math.max(12, mark.width * 3)
    return { x: first.x - radius, y: first.y - radius, width: radius * 2, height: radius * 2 }
  }
  const xs = mark.points.map(point => point.x)
  const ys = mark.points.map(point => point.y)
  const x = Math.min(...xs)
  const y = Math.min(...ys)
  return { x, y, width: Math.max(...xs) - x, height: Math.max(...ys) - y }
}

function segmentDistance(point: Point, a: Point, b: Point): number {
  const dx = b.x - a.x
  const dy = b.y - a.y
  const length = dx * dx + dy * dy
  const t = length ? Math.max(0, Math.min(1, ((point.x - a.x) * dx + (point.y - a.y) * dy) / length)) : 0
  return Math.hypot(point.x - a.x - t * dx, point.y - a.y - t * dy)
}

export function hitMark(mark: Mark, point: Point, tolerance = 5): boolean {
  if (!mark.points.length) return false
  const strokeWidth = mark.kind === 'highlight' ? Math.max(8, mark.width * 4) : Math.max(1, mark.width)
  const padding = Math.max(0, tolerance) + strokeWidth / 2
  if (mark.kind === 'pen' || mark.kind === 'line' || mark.kind === 'arrow' || mark.kind === 'highlight') {
    if (mark.points.length === 1) return segmentDistance(point, mark.points[0], mark.points[0]) <= padding
    return mark.points.slice(1).some((end, index) => segmentDistance(point, mark.points[index], end) <= padding)
  }
  const bounds = markBounds(mark)
  return point.x >= bounds.x - padding && point.x <= bounds.x + bounds.width + padding && point.y >= bounds.y - padding && point.y <= bounds.y + bounds.height + padding
}

export function translateMark(mark: Mark, dx: number, dy: number): Mark {
  return { ...mark, points: mark.points.map(point => ({ x: point.x + dx, y: point.y + dy })) }
}

function applyEffect(ctx: CanvasRenderingContext2D, mark: Mark, crop: Bounds): void {
  const bounds = markBounds(mark)
  const x = Math.max(0, Math.floor(bounds.x - crop.x))
  const y = Math.max(0, Math.floor(bounds.y - crop.y))
  const right = Math.min(ctx.canvas.width, Math.ceil(bounds.x + bounds.width - crop.x))
  const bottom = Math.min(ctx.canvas.height, Math.ceil(bounds.y + bounds.height - crop.y))
  const width = right - x
  const height = bottom - y
  if (width <= 0 || height <= 0) return
  if (mark.kind === 'redact') {
    ctx.save()
    ctx.setTransform(1, 0, 0, 1, 0, 0)
    ctx.globalAlpha = 1
    ctx.globalCompositeOperation = 'source-over'
    ctx.fillStyle = '#000'
    ctx.fillRect(x, y, width, height)
    ctx.restore()
    return
  }
  const image = ctx.getImageData(x, y, width, height)
  const data = image.data
  if (mark.kind === 'pixelate') {
    const block = Math.max(4, Math.round(mark.width * 3))
    for (let by = 0; by < height; by += block) {
      for (let bx = 0; bx < width; bx += block) {
        const endX = Math.min(width, bx + block)
        const endY = Math.min(height, by + block)
        const sums = [0, 0, 0, 0]
        for (let py = by; py < endY; py++) for (let px = bx; px < endX; px++) {
          const index = (py * width + px) * 4
          for (let c = 0; c < 4; c++) sums[c] += data[index + c]
        }
        const count = (endX - bx) * (endY - by)
        for (let py = by; py < endY; py++) for (let px = bx; px < endX; px++) {
          const index = (py * width + px) * 4
          for (let c = 0; c < 4; c++) data[index + c] = sums[c] / count
        }
      }
    }
  } else {
    // Two sliding box passes keep blur cost linear even for large radii.
    const radius = Math.max(2, Math.round(mark.width * 2))
    const temp = new Uint8ClampedArray(data.length)
    for (let pass = 0; pass < 2; pass++) {
      const input = pass === 0 ? data : temp
      const output = pass === 0 ? temp : data
      const lines = pass === 0 ? height : width
      const length = pass === 0 ? width : height
      const index = (line: number, position: number, channel: number) => (pass === 0 ? line * width + position : position * width + line) * 4 + channel
      for (let line = 0; line < lines; line++) {
        for (let channel = 0; channel < 4; channel++) {
          let sum = 0
          for (let p = 0; p <= Math.min(radius, length - 1); p++) sum += input[index(line, p, channel)]
          for (let p = 0; p < length; p++) {
            const start = Math.max(0, p - radius)
            const end = Math.min(length - 1, p + radius)
            output[index(line, p, channel)] = sum / (end - start + 1)
            if (p - radius >= 0) sum -= input[index(line, p - radius, channel)]
            if (p + radius + 1 < length) sum += input[index(line, p + radius + 1, channel)]
          }
        }
      }
    }
  }
  ctx.putImageData(image, x, y)
}

export function renderEditor(canvas: HTMLCanvasElement, image: CanvasImageSource, crop: Bounds, marks: readonly Mark[]): void {
  canvas.width = Math.max(0, Math.floor(crop.width))
  canvas.height = Math.max(0, Math.floor(crop.height))
  if (!canvas.width || !canvas.height) return
  const ctx = canvas.getContext('2d')
  if (!ctx) throw new Error('Could not create screenshot editor canvas context')
  ctx.drawImage(image, -crop.x, -crop.y)
  ctx.translate(-crop.x, -crop.y)
  for (const mark of marks) {
    if (!mark.points.length) continue
    if (mark.kind === 'blur' || mark.kind === 'pixelate' || mark.kind === 'redact') {
      applyEffect(ctx, mark, crop)
      continue
    }
    const first = mark.points[0]
    const last = mark.points[mark.points.length - 1]
    const bounds = boundsBetween(first, last)
    ctx.save()
    ctx.strokeStyle = mark.color
    ctx.fillStyle = mark.color
    ctx.lineWidth = Math.max(1, mark.width)
    ctx.lineCap = 'round'
    ctx.lineJoin = 'round'
    if (mark.kind === 'text') {
      const size = textSize(mark)
      ctx.font = `${size}px sans-serif`
      ctx.textBaseline = 'top'
      ;(mark.text || '').split('\n').forEach((line, index) => ctx.fillText(line, first.x, first.y + index * size * 1.2))
    } else if (mark.kind === 'step') {
      const radius = Math.max(12, mark.width * 3)
      ctx.beginPath()
      ctx.arc(first.x, first.y, radius, 0, Math.PI * 2)
      ctx.fill()
      ctx.fillStyle = '#fff'
      ctx.font = `bold ${radius}px sans-serif`
      ctx.textAlign = 'center'
      ctx.textBaseline = 'middle'
      ctx.fillText(String(mark.step ?? 1), first.x, first.y)
    } else if (mark.kind === 'rectangle') {
      ctx.strokeRect(bounds.x, bounds.y, bounds.width, bounds.height)
    } else if (mark.kind === 'ellipse') {
      if (bounds.width && bounds.height) {
        ctx.beginPath()
        ctx.ellipse(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2, bounds.width / 2, bounds.height / 2, 0, 0, Math.PI * 2)
        ctx.stroke()
      }
    } else {
      if (mark.kind === 'highlight') {
        ctx.globalAlpha = 0.35
        ctx.lineWidth = Math.max(8, mark.width * 4)
      }
      ctx.beginPath()
      ctx.moveTo(first.x, first.y)
      for (const point of mark.points.slice(1)) ctx.lineTo(point.x, point.y)
      if (mark.points.length === 1) ctx.lineTo(first.x, first.y)
      ctx.stroke()
      if (mark.kind === 'arrow') {
        const angle = Math.atan2(last.y - first.y, last.x - first.x)
        const length = Math.hypot(last.x - first.x, last.y - first.y)
        if (length) {
          const size = Math.min(length, Math.max(10, mark.width * 4))
          ctx.beginPath()
          ctx.moveTo(last.x, last.y)
          ctx.lineTo(last.x - size * Math.cos(angle - Math.PI / 6), last.y - size * Math.sin(angle - Math.PI / 6))
          ctx.moveTo(last.x, last.y)
          ctx.lineTo(last.x - size * Math.cos(angle + Math.PI / 6), last.y - size * Math.sin(angle + Math.PI / 6))
          ctx.stroke()
        }
      }
    }
    ctx.restore()
  }
}
