import { call } from './commands'

export interface JavaSource { path: string; content: string }
export interface JavaDraft {
  revision: number; name: string; entrypoint: string; minecraft: string; imported: boolean
  files: JavaSource[]; proposal: JavaSource[]; messages: { role: 'user' | 'assistant'; content: string }[]
  diagnostics: string | null; built: boolean
}
export type JavaInput = { kind: 'new'; id: string; name: string } | { kind: 'installed'; instanceId: string; fileName: string } | { kind: 'pickJar'; expectedName?: string; grantedPath?: string }
export const javaWorkshop = {
  status: () => call<JavaDraft | null>('java_workshop_status'),
  start: (expected: number | null, minecraft: string, input: JavaInput) => call<JavaDraft | null>('java_workshop_start', { expected, minecraft, input }),
  sources: (revision: number) => call<JavaDraft | null>('java_workshop_sources', { revision }),
  ask: (revision: number, destination: string, model: string, message: string, includeDiagnostics: boolean) => call<JavaDraft>('java_workshop_ask', { revision, destination, model, message, includeDiagnostics }),
  review: (revision: number, apply: boolean) => call<JavaDraft>('java_workshop_review', { revision, apply }),
  build: (revision: number) => call<JavaDraft | null>('java_workshop_build', { revision }),
  recover: (revision: number) => call<JavaDraft | null>('java_workshop_recover', { revision }),
  install: (revision: number, instanceId: string) => call<string>('java_workshop_install', { revision, instanceId }),
  export: (revision: number) => call<boolean>('java_workshop_export', { revision }),
  clear: (revision: number) => call<void>('java_workshop_clear', { revision }),
}
