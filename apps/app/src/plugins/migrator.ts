import { invoke } from '@tauri-apps/api/core'
import { readPluginFile, readResourceFile } from '../api/commands'
import { usePluginsStore } from '../stores/plugins'

export type MigratorResult = { id: string } & (
  | { status: 'found'; candidate: { platform: 'modrinth' | 'curseforge'; projectId: string; versionId: string; fileName: string } }
  | { status: 'not_found' | 'check_failed'; reason: string }
  | { status: 'disabled' }
)
type Target = { minecraftVersion: string; loader: 'fabric' | 'forge' | 'neoforge' | 'quilt' }
type Input = { id: string; fileName: string; path?: string }
type Entry = { status: string; reason: string | null; selected: { provider: string; projectId: string; versionId: string; filename: string } | null }
const MAX_JAR = 128 * 1024 * 1024
const TIMEOUT = 120_000
const message = (error: unknown) => error instanceof Error ? error.message : String(error)

const abortError = () => new DOMException('Migration check cancelled', 'AbortError')
function checkAbort(signal?: AbortSignal) { if (signal?.aborted) throw abortError() }

async function abortable<T>(signal: AbortSignal | undefined, start: () => Promise<T>): Promise<T> {
  checkAbort(signal)
  if (!signal) return start()
  return new Promise<T>((resolve, reject) => {
    const cancel = () => { signal.removeEventListener('abort', cancel); reject(abortError()) }
    signal.addEventListener('abort', cancel, { once: true })
    Promise.resolve().then(() => { checkAbort(signal); return start() }).then(resolve, reject).finally(() => signal.removeEventListener('abort', cancel))
  })
}

async function resolve(glue: string, wasm: ArrayBuffer, jar: ArrayBuffer, target: Target, signal?: AbortSignal): Promise<{ entry: Entry; warnings: string[] }> {
  checkAbort(signal)
  const worker = new Worker(new URL('./migrator.worker.ts', import.meta.url), { type: 'module' })
  try {
    return await new Promise((resolve, reject) => {
      let settled = false
      const done = (action: () => void) => {
        if (settled) return
        settled = true
        clearTimeout(timer)
        signal?.removeEventListener('abort', cancel)
        action()
      }
      const cancel = () => done(() => reject(abortError()))
      const timer = setTimeout(() => done(() => reject(new Error('Migrator timed out'))), TIMEOUT)
      signal?.addEventListener('abort', cancel, { once: true })
      if (signal?.aborted) { cancel(); return }
      worker.onerror = (event) => done(() => reject(new Error(event.message || 'Migrator worker failed')))
      worker.onmessageerror = () => done(() => reject(new Error('Invalid migrator worker message')))
      worker.onmessage = ({ data }) => {
        if (settled || signal?.aborted) return
        if (data.type === 'fetch') {
          invoke('migrator_catalog_request', { request: data.request }).then(
            (value) => { if (!settled && !signal?.aborted) worker.postMessage({ type: 'fetchResult', id: data.id, value }) },
            (error: unknown) => { if (!settled && !signal?.aborted) worker.postMessage({ type: 'fetchResult', id: data.id, error: message(error) }) },
          )
        } else if (data.type === 'result') done(() => resolve({ entry: data.entry, warnings: data.warnings }))
        else if (data.type === 'error') done(() => reject(new Error(data.message)))
      }
      worker.postMessage({ type: 'start', glue, wasm, jar, target }, [wasm, jar])
    })
  } finally { worker.terminate() }
}

/** Identifies JARs via the installed official migrator, without converting or downloading files. */
export async function checkMigratorFiles(instanceId: string, files: Input[], target: Target, signal?: AbortSignal): Promise<MigratorResult[]> {
  checkAbort(signal)
  const store = usePluginsStore()
  let info
  try { await abortable(signal, () => store.reload()); info = await abortable(signal, () => store.infoOf('modpacks-migrator')) }
  catch (error) { checkAbort(signal); return files.map(({ id }) => ({ id, status: 'check_failed', reason: message(error) })) }
  if (info.source !== 'installed' || !info.enabled) return files.map(({ id }) => ({ id, status: 'disabled' }))
  const glueName = info.files.find((file) => file.endsWith('.js'))
  const wasmName = info.files.find((file) => file.endsWith('.wasm'))
  if (!glueName || !wasmName) return files.map(({ id }) => ({ id, status: 'check_failed', reason: 'Migrator files are missing' }))
  let glue: string
  let wasm: ArrayBuffer
  try {
    const [code, binary] = await abortable(signal, () => Promise.all([readPluginFile(info.id, info.version, glueName), readPluginFile(info.id, info.version, wasmName)]))
    glue = new TextDecoder().decode(code); wasm = binary
  } catch (error) { checkAbort(signal); return files.map(({ id }) => ({ id, status: 'check_failed', reason: message(error) })) }
  const results: MigratorResult[] = []
  for (const file of files) {
    try {
      await abortable(signal, () => store.reload())
      const current = await abortable(signal, () => store.infoOf('modpacks-migrator'))
      if (!current.enabled || current.source !== 'installed') {
        results.push({ id: file.id, status: 'disabled' })
        continue
      }
      if (current.version !== info.version) throw new Error('Migrator was updated; retry the check')
      const bytes = await abortable(signal, () => file.path ? invoke<ArrayBuffer>('migrator_pick_jar', { path: file.path }) : readResourceFile(instanceId, 'mod', file.fileName))
      if (bytes.byteLength > MAX_JAR) throw new Error('JAR exceeds 128 MiB')
      await abortable(signal, () => store.reload())
      const beforeRun = await abortable(signal, () => store.infoOf('modpacks-migrator'))
      if (!beforeRun.enabled || beforeRun.source !== 'installed') {
        results.push({ id: file.id, status: 'disabled' })
        continue
      }
      if (beforeRun.version !== info.version) throw new Error('Migrator was updated; retry the check')
      const { entry, warnings } = await resolve(glue, wasm.slice(0), bytes, target, signal)
      const candidate = entry.selected
      if ((entry.status === 'updated' || entry.status === 'unchanged') && candidate && (candidate.provider === 'modrinth' || candidate.provider === 'curseforge') && candidate.projectId && candidate.versionId && candidate.filename) {
        results.push({ id: file.id, status: 'found', candidate: { platform: candidate.provider, projectId: candidate.projectId, versionId: candidate.versionId, fileName: candidate.filename } })
      } else if (warnings.length || !['not_found', 'no_compatible_version'].includes(entry.status)) {
        results.push({ id: file.id, status: 'check_failed', reason: entry.reason || warnings.join('; ') || 'Migrator could not check this JAR' })
      } else results.push({ id: file.id, status: 'not_found', reason: entry.reason || 'No compatible catalog version found' })
    } catch (error) { checkAbort(signal); results.push({ id: file.id, status: 'check_failed', reason: message(error) }) }
  }
  return results
}
