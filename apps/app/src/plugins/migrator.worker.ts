/* The official glue and WASM execute only here, never in the launcher page. */
interface Candidate { provider: string; projectId: string; versionId: string; filename: string }
interface Entry { inputId: string; status: string; reason: string | null; selected: Candidate | null }
interface Resolution { entries: Entry[]; warnings: string[] }
interface Migrator {
  analyzeZip(size: number): { inputs: { id: string }[] }
  resolveMods(request: unknown): Promise<Resolution>
  free(): void
}
interface Module {
  default(init: { module_or_path: ArrayBuffer }): Promise<unknown>
  BrowserMigrator: new (adapter: unknown) => Migrator
}
type Request = { type: 'start'; glue: string; wasm: ArrayBuffer; jar: ArrayBuffer; target: unknown }
  | { type: 'fetchResult'; id: number; value?: { status: number; headers: [string, string][]; body: number[] }; error?: string }
const scope = self as unknown as { onmessage: ((e: MessageEvent<Request>) => void) | null; postMessage(data: unknown): void }
let next = 0
const pending = new Map<number, { resolve: (v: unknown) => void; reject: (e: Error) => void }>()

// A minimal stored ZIP avoids compression and never persists the JAR to disk.
function zip(jar: Uint8Array): Uint8Array {
  const name = new TextEncoder().encode('mods/input.jar')
  let crc = 0xffffffff
  for (const byte of jar) {
    crc ^= byte
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (0xedb88320 & -(crc & 1))
  }
  crc = (crc ^ 0xffffffff) >>> 0
  const localSize = 30 + name.length + jar.length
  const centralSize = 46 + name.length
  const bytes = new Uint8Array(localSize + centralSize + 22)
  const view = new DataView(bytes.buffer)
  const u16 = (offset: number, n: number) => view.setUint16(offset, n, true)
  const u32 = (offset: number, n: number) => view.setUint32(offset, n, true)
  u32(0, 0x04034b50); u16(4, 20); u32(14, crc); u32(18, jar.length); u32(22, jar.length); u16(26, name.length)
  bytes.set(name, 30); bytes.set(jar, 30 + name.length)
  const c = localSize
  u32(c, 0x02014b50); u16(c + 4, 20); u16(c + 6, 20); u32(c + 16, crc); u32(c + 20, jar.length); u32(c + 24, jar.length); u16(c + 28, name.length)
  bytes.set(name, c + 46)
  const end = c + centralSize
  u32(end, 0x06054b50); u16(end + 8, 1); u16(end + 10, 1); u32(end + 12, centralSize); u32(end + 16, c)
  return bytes
}

scope.onmessage = async ({ data }) => {
  if (data.type === 'fetchResult') {
    const call = pending.get(data.id)
    if (!call) return
    pending.delete(data.id)
    if (data.error) call.reject(new Error(data.error))
    else if (data.value) call.resolve({ ...data.value, body: new Uint8Array(data.value.body) })
    else call.reject(new Error('Invalid catalog response'))
    return
  }
  let instance: Migrator | undefined
  const url = URL.createObjectURL(new Blob([data.glue], { type: 'text/javascript' }))
  try {
    const module = await import(/* @vite-ignore */ url) as Module
    await module.default({ module_or_path: data.wasm })
    const input = zip(new Uint8Array(data.jar))
    instance = new module.BrowserMigrator({
      readInput: (offset: number, length: number) => input.slice(offset, offset + length),
      progress: () => {},
      fetch: (method: string, url: string, headers: [string, string][], body: Uint8Array, maxBytes: number) => new Promise((resolve, reject) => {
        const id = ++next
        pending.set(id, { resolve, reject })
        scope.postMessage({ type: 'fetch', id, request: { method, url, headers, body: Array.from(body), maxBytes } })
      }),
    })
    const analysis = instance.analyzeZip(input.length)
    if (analysis.inputs.length !== 1) throw new Error('The migrator did not analyze the JAR')
    const resolution = await instance.resolveMods({ target: data.target, providers: ['modrinth', 'curseforge'], includeDependencies: false, allowedChannels: ['release', 'beta', 'alpha'], selections: [] })
    const entry = resolution.entries.find((value) => value.inputId === analysis.inputs[0].id)
    if (!entry) throw new Error('The migrator returned no result for the JAR')
    scope.postMessage({ type: 'result', entry, warnings: resolution.warnings })
  } catch (error) {
    scope.postMessage({ type: 'error', message: error instanceof Error ? error.message : String(error) })
  } finally {
    instance?.free()
    URL.revokeObjectURL(url)
  }
}
export {}
