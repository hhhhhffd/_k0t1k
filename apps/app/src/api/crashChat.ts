import { call } from './commands'

export type CrashFileKind = 'report' | 'log'
export interface CrashFile { kind: CrashFileKind; source: string; name: string; text: string; truncated: boolean }
export interface CrashChatPreview { source: string; exitStatus: string; files: CrashFile[] }
export interface CrashTurn { role: 'user' | 'assistant'; content: string }

export function prepareCrashChat(source: string): Promise<CrashChatPreview> {
  return call<CrashChatPreview>('prepare_crash_chat', { source })
}

export function sendCrashChat(source: string, files: CrashFile[], history: CrashTurn[], message: string, destination: string, model: string, language: 'ru' | 'en'): Promise<string> {
  return call<string>('send_crash_chat', { source, files, history, message, destination, model, language })
}
