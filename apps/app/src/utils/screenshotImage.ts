import * as api from '../api/commands'
import type { MediaSource } from '../api/types'
import { t } from '../i18n'

export type ScreenshotImage = { source: MediaSource; instanceId: string | null; fileName: string; path: string }
const MAX_PIXELS = 24_000_000

export async function loadScreenshotImage(item: ScreenshotImage): Promise<ImageBitmap> {
  // Asset URLs may be cross-origin. Reading over IPC keeps the canvas exportable.
  let blob: Blob
  if (api.isTauri) blob = new Blob([await api.readMediaForEdit(item)])
  else {
    const response = await fetch(api.fileUrl(item.path))
    if (!response.ok) throw new Error(t.editor.loadFailed)
    blob = await response.blob()
  }
  const bitmap = await createImageBitmap(blob)
  if (!bitmap.width || !bitmap.height || bitmap.width * bitmap.height > MAX_PIXELS) {
    bitmap.close()
    throw new Error(t.editor.tooLarge)
  }
  return bitmap
}

export function screenshotPng(canvas: HTMLCanvasElement): Promise<Blob> {
  return new Promise((resolve, reject) => canvas.toBlob((blob) => blob ? resolve(blob) : reject(new Error(t.editor.encodeFailed)), 'image/png'))
}

function nativeClipboard() {
  return api.isTauri && navigator.userAgent.includes('Windows')
}

function writeClipboardPng(image: () => Promise<Blob>): Promise<void> {
  if (!navigator.clipboard?.write || typeof ClipboardItem === 'undefined') {
    return Promise.reject(new Error(t.editor.copyUnavailable))
  }
  // Start the write in the same gesture even if encoding is still in progress.
  return navigator.clipboard.write([new ClipboardItem({ 'image/png': image() })])
}

export function copyScreenshotCanvas(canvas: HTMLCanvasElement): Promise<void> {
  if (!nativeClipboard()) return writeClipboardPng(() => screenshotPng(canvas))
  const ctx = canvas.getContext('2d')
  if (!ctx) return Promise.reject(new Error(t.editor.encodeFailed))
  const pixels = ctx.getImageData(0, 0, canvas.width, canvas.height).data
  return api.copyEditedImage(new Uint8Array(pixels.buffer, pixels.byteOffset, pixels.byteLength), canvas.width, canvas.height)
}

async function withOriginalCanvas<T>(item: ScreenshotImage, action: (canvas: HTMLCanvasElement) => Promise<T>): Promise<T> {
  const source = await loadScreenshotImage(item)
  const canvas = document.createElement('canvas')
  try {
    canvas.width = source.width
    canvas.height = source.height
    const ctx = canvas.getContext('2d')
    if (!ctx) throw new Error(t.editor.encodeFailed)
    ctx.drawImage(source, 0, 0)
    return await action(canvas)
  } finally {
    source.close()
    canvas.width = 0
    canvas.height = 0
  }
}

export function copyOriginalScreenshot(item: ScreenshotImage): Promise<void> {
  if (nativeClipboard()) return withOriginalCanvas(item, copyScreenshotCanvas)
  return writeClipboardPng(() => withOriginalCanvas(item, screenshotPng))
}
