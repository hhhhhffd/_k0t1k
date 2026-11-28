<script setup lang="ts">
import { ArrowUp, ChevronDown, FileText, LoaderCircle, Paperclip, Plus, Settings2, Square, Terminal } from '@lucide/vue'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'
import { language } from '../i18n'
import { chatText } from '../i18n/chat'
import AiAnswer from './AiAnswer.vue'

export interface ChatMessage {
  role: 'user' | 'assistant'
  content: string
  attachments?: readonly { kind: string; name: string; previewable?: boolean }[]
}
const props = withDefaults(defineProps<{
  messages: readonly ChatMessage[]; busy?: boolean; disabled?: boolean; configured: boolean
  model?: string; destination?: string; placeholder?: string; status?: string; allowEmpty?: boolean
  cancellable?: boolean; inspectable?: boolean; showEmpty?: boolean
}>(), { cancellable: true, showEmpty: true })
const text = defineModel<string>({ required: true })
const emit = defineEmits<{ send: []; configure: []; logs: []; stop: []; previewAttachment: [messageIndex: number, attachmentIndex: number] }>()
const labels = computed(() => chatText[language.value])
const canSend = computed(() => props.configured && !props.busy && !props.disabled && (!!text.value.trim() || props.allowEmpty))
const timeline = ref<HTMLElement>()
const input = ref<HTMLTextAreaElement>()
const tools = ref<HTMLElement>()
const toolsButton = ref<HTMLButtonElement>()
const toolsOpen = ref(false)
const toolsId = useId()
const composeId = useId()
const stickToEnd = ref(true)
const recipientHost = computed(() => { try { return new URL(props.destination ?? '').host } catch { return props.destination } })

function focus() { input.value?.focus({ preventScroll: true }) }
function scrollToEnd() { if (timeline.value) timeline.value.scrollTop = timeline.value.scrollHeight }
function follow() {
  const el = timeline.value
  if (el && el.clientHeight) stickToEnd.value = el.scrollHeight - el.clientHeight - el.scrollTop < 72
}
function sizeInput() {
  const el = input.value
  if (!el || !el.offsetWidth) return
  el.style.height = 'auto'
  el.style.height = `${el.scrollHeight}px`
}
function send() {
  if (!canSend.value) return
  closeTools(); stickToEnd.value = true; emit('send')
}
function onEnter(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229 || event.shiftKey || event.altKey) return
  event.preventDefault()
  if (!event.repeat) send()
}
function closeTools() { toolsOpen.value = false }
function onOutside(e: PointerEvent) { if (!tools.value?.contains(e.target as Node)) closeTools() }
function onEscape(e: KeyboardEvent) {
  if (e.key !== 'Escape' || !toolsOpen.value) return
  e.preventDefault(); e.stopPropagation(); closeTools(); toolsButton.value?.focus()
}
watch(toolsOpen, open => {
  if (open) {
    document.addEventListener('pointerdown', onOutside)
    void nextTick(() => tools.value?.querySelector<HTMLButtonElement>('[data-chat-tools] button:not(:disabled)')?.focus())
  } else document.removeEventListener('pointerdown', onOutside)
})
watch(() => [props.messages.length, props.messages[props.messages.length - 1]?.content, props.busy, props.status] as const, () => {
  if (stickToEnd.value) void nextTick(scrollToEnd)
})
watch(text, () => { void nextTick(sizeInput) })
onMounted(() => { window.addEventListener('resize', sizeInput); sizeInput(); scrollToEnd() })
onBeforeUnmount(() => { document.removeEventListener('pointerdown', onOutside); window.removeEventListener('resize', sizeInput) })
defineExpose({ focus, scrollToEnd })
</script>

<template>
  <section class="chat-frame flex min-h-0 min-w-0 flex-1 flex-col" :aria-label="labels.conversation">
    <slot name="top" />
    <div ref="timeline" class="chat-scroll min-h-0 flex-1 overflow-y-auto overscroll-contain" @scroll.passive="follow">
      <div class="chat-column flex min-h-full flex-col py-4">
        <div v-if="showEmpty && !messages.length" class="my-auto py-5 text-center"><slot name="empty" /></div>
        <div class="flex min-w-0 flex-col gap-5" role="log" aria-live="polite" :aria-label="labels.conversation">
          <article v-for="(m, index) in messages" :key="index" class="turn min-w-0" :class="m.role === 'user' ? 'turn-user' : 'turn-assistant'" :aria-label="m.role === 'user' ? labels.you : labels.assistant">
            <div v-if="m.role === 'assistant'" class="mb-1.5 flex items-center gap-2 text-xs font-semibold text-muted"><Terminal :size="14" class="text-accent" aria-hidden="true" />{{ labels.assistant }}</div>
            <div v-if="m.attachments?.length" class="mb-1.5 flex flex-wrap gap-1.5">
              <template v-for="(file, n) in m.attachments" :key="file.kind + ':' + file.name">
                <button v-if="inspectable && file.previewable !== false" type="button" class="sent-file" :title="labels.preview" @click="emit('previewAttachment', index, n)"><FileText :size="13" aria-hidden="true" /><span class="truncate">{{ file.name }}</span></button>
                <span v-else class="sent-file"><Paperclip :size="13" aria-hidden="true" /><span class="truncate">{{ file.name }}</span></span>
              </template>
            </div>
            <AiAnswer v-if="m.role === 'assistant'" :source="m.content" /><p v-else class="selectable whitespace-pre-wrap break-words">{{ m.content }}</p>
          </article>
        </div>
        <p v-if="busy" role="status" class="mt-3 flex items-center gap-2 break-words text-sm text-muted"><LoaderCircle class="shrink-0 animate-spin" :size="15" aria-hidden="true" />{{ status || labels.pending }}</p>
        <slot name="activity" />
      </div>
    </div>
    <div class="chat-column shrink-0 pb-3 pt-1">
      <slot name="hint" />
      <div class="chat-composer">
        <slot name="attachments" />
        <form :id="composeId" @submit.prevent="send">
          <textarea ref="input" v-model="text" rows="1" maxlength="4000" :aria-label="labels.message" :title="labels.lineBreak" :placeholder="placeholder || labels.message" @keydown.enter="onEnter" />
        </form>
        <div class="flex min-w-0 flex-wrap items-center gap-1.5">
          <div ref="tools" class="relative shrink-0" @keydown="onEscape" @focusout="e => { if (e.relatedTarget && !tools?.contains(e.relatedTarget as Node)) closeTools() }">
            <button ref="toolsButton" type="button" class="btn btn-icon" :disabled="busy" :aria-label="labels.attach" :title="labels.attach" :aria-expanded="toolsOpen" :aria-controls="toolsId" @click="toolsOpen = !toolsOpen"><Plus :size="18" /></button>
            <div v-if="toolsOpen" :id="toolsId" data-chat-tools role="group" :aria-label="labels.attach" class="chat-tools card">
              <slot name="tools" :close="closeTools" />
              <button type="button" class="tool w-full" @click="closeTools(); emit('logs')"><FileText :size="15" aria-hidden="true" />{{ labels.crashFiles }}</button>
            </div>
          </div>
          <slot name="options" />
          <button v-if="configured" type="button" class="model-button" :aria-label="`${labels.chooseModel}: ${model || '—'}`" :title="[model, destination].filter(Boolean).join(' · ') || labels.chooseModel" @click="emit('configure')">
            <Settings2 :size="14" class="shrink-0" aria-hidden="true" /><span class="min-w-0 text-left"><span class="block truncate">{{ model || labels.chooseModel }}</span><small v-if="recipientHost" class="mobile-host truncate">{{ recipientHost }}</small></span><ChevronDown :size="12" class="shrink-0" aria-hidden="true" />
          </button>
          <span v-if="configured && recipientHost" class="recipient truncate text-xs text-muted" :title="destination">{{ recipientHost }}</span>
          <button v-if="busy && cancellable" type="button" class="btn btn-icon ml-auto shrink-0" :aria-label="labels.stop" :title="labels.stop" @click="emit('stop')"><Square :size="14" /></button>
          <button v-else-if="configured" class="btn btn-primary btn-icon ml-auto shrink-0" type="submit" :form="composeId" :disabled="!canSend" :aria-label="labels.send" :title="labels.send"><ArrowUp :size="18" /></button>
          <button v-else type="button" class="btn btn-primary ml-auto" @click="emit('configure')">{{ labels.chooseModel }}</button>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.chat-column { width: 100%; max-width: 54rem; min-width: 0; margin-inline: auto; padding-inline: clamp(.75rem, 2.5vw, 2rem); }
.chat-scroll { scrollbar-gutter: stable both-edges; }
.turn-user { align-self: flex-end; width: fit-content; max-width: 86%; border-radius: 1rem 1rem .3rem 1rem; background: var(--c-raised); padding: .6rem .95rem; line-height: 1.5; overflow-wrap: anywhere; }
.turn-assistant { align-self: stretch; overflow-wrap: anywhere; }
.sent-file { display: inline-flex; align-items: center; gap: .4rem; max-width: 100%; color: var(--c-muted); font-size: .75rem; }
button.sent-file:hover, .model-button:hover { color: var(--c-fg); }
.chat-composer { position: relative; border: 1px solid var(--c-line); border-radius: 1rem; background: var(--c-surface); padding: .5rem .65rem .55rem; }
.chat-composer:focus-within { border-color: color-mix(in srgb, var(--c-accent) 55%, var(--c-line)); }
.chat-composer textarea { display: block; width: 100%; min-height: 2.6rem; max-height: min(10rem, 23dvh); overflow-y: auto; resize: none; padding: .45rem .25rem; background: transparent; outline: none; font: inherit; color: var(--c-fg); line-height: 1.5; }
.chat-composer textarea::placeholder { color: var(--c-muted); }
.chat-tools { position: absolute; z-index: 25; bottom: calc(100% + .55rem); left: 0; width: max-content; max-width: min(20rem, 82vw); max-height: min(22rem, 53dvh); overflow-y: auto; padding: .3rem; box-shadow: var(--shadow-pop); }
.model-button { display: inline-flex; align-items: center; gap: .35rem; max-width: min(15rem, 42%); min-width: 0; min-height: 2rem; border-radius: .45rem; padding: .2rem .4rem; color: var(--c-muted); font-size: .8rem; }
.recipient { max-width: 16rem; }
.mobile-host { display: none; }
@media (max-width: 620px) { .recipient { display: none; } .mobile-host { display: block; font-size: .65rem; } .turn-user { max-width: 94%; } .chat-scroll { scrollbar-gutter: auto; } }
</style>
