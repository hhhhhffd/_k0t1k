import { call } from './commands'
import type { LoaderId } from './types'
import type { CrashFile } from './crashChat'

export interface JavaSource { path: string; content: string }
export interface JavaDraft {
  sessionId: string; revision: number; name: string; entrypoint: string; minecraft: string; loader: LoaderId; loaderVersion: string; imported: boolean
  files: JavaSource[]; proposal: JavaSource[]; messages: { role: 'user' | 'assistant'; content: string; attachments?: { kind: string; name: string }[] }[]
  diagnostics: string | null; built: boolean
  fileName: string | null; needsSources: boolean
  environment: { minecraft: string; loaderVersion: string; fabricApi?: string | null; loomVersion?: string; javaMajor: number; remap?: boolean } | null
  dependencies: string[]; deletes: string[]; checkedProposal: boolean
}
export type JavaInput = { kind: 'new'; id: string; name: string } | { kind: 'installed'; instanceId: string; fileName: string } | { kind: 'pickJar'; expectedName?: string; grantedPath?: string } | { kind: 'pickProject' }
export const javaWorkshop = {
  status: () => call<JavaDraft | null>('java_workshop_status'),
  activate: (sessionId: string | null) => call<JavaDraft | null>('java_workshop_activate', { sessionId }),
  start: (expected: number | null, minecraft: string, input: JavaInput, loader: LoaderId, loaderVersion: string, sessionId: string) => call<JavaDraft | null>('java_workshop_start', { expected, minecraft, input, loader, loaderVersion, sessionId }),
  retarget: (revision: number, minecraft: string, loader: LoaderId, loaderVersion: string) => call<JavaDraft>('java_workshop_retarget', { revision, minecraft, loader, loaderVersion }),
  sources: (revision: number) => call<JavaDraft | null>('java_workshop_sources', { revision }),
  ask: (revision: number, destination: string, model: string, message: string, includeDiagnostics: boolean, crash?: { source: string; files: CrashFile[] }) => call<JavaDraft>('java_workshop_ask', { revision, destination, model, message, includeDiagnostics, crash }),
  review: (revision: number, apply: boolean) => call<JavaDraft>('java_workshop_review', { revision, apply }),
  build: (revision: number, allowNetwork: boolean) => call<JavaDraft>('java_workshop_build', { revision, allowNetwork }),
  verify: (revision: number, destination: string, model: string, allowNetwork: boolean) => call<JavaDraft>('java_workshop_verify', { revision, destination, model, allowNetwork }),
  addLibrary: (revision: number, modDependency: boolean) => call<JavaDraft | null>('java_workshop_add_library', { revision, modDependency }),
  exportProject: (revision: number) => call<boolean>('java_workshop_export_project', { revision }),
  cancel: () => call<void>('java_workshop_cancel'),
  progress: () => call<string | null>('java_workshop_progress'),
  recover: (revision: number) => call<JavaDraft | null>('java_workshop_recover', { revision }),
  install: (revision: number, instanceId: string) => call<string>('java_workshop_install', { revision, instanceId }),
  export: (revision: number) => call<boolean>('java_workshop_export', { revision }),
  clear: (revision: number) => call<void>('java_workshop_clear', { revision }),
}
