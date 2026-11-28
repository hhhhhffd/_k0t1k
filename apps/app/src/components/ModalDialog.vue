<script setup lang="ts">
import { X } from '@lucide/vue'
import { nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { t } from '../i18n'

/** Widths grow with the window; `large` fills most of it. */
const props = withDefaults(defineProps<{ title: string; size?: 'sm' | 'md' | 'lg'; large?: boolean; compact?: boolean; exclusive?: boolean }>(), { size: 'md' })
const emit = defineEmits<{ close: [] }>()
const dialog = ref<HTMLElement>()

function focusable() {
  return [...(dialog.value?.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href], [tabindex]:not([tabindex="-1"])') ?? [])].filter((element) => element.getClientRects().length > 0)
}
function onKey(e: KeyboardEvent) {
  if (props.exclusive && e.key === 'Escape') {
    e.preventDefault()
    e.stopImmediatePropagation()
  } else if (props.exclusive && e.key === 'Tab') {
    const items = focusable()
    const index = items.indexOf(document.activeElement as HTMLElement)
    if (!items.length) { e.preventDefault(); dialog.value?.focus() }
    else if (index === -1 || (e.shiftKey && index === 0) || (!e.shiftKey && index === items.length - 1)) {
      e.preventDefault()
      ;(e.shiftKey ? items[items.length - 1] : items[0])?.focus()
    }
  } else if (e.key === 'Escape') emit('close')
}
function focusDialog() {
  // A held Enter from the opener must not activate the only currently available button: Cancel.
  ;(dialog.value?.querySelector<HTMLElement>('input:not(:disabled)') ?? dialog.value)?.focus()
}
function onFocus(e: FocusEvent) {
  if (props.exclusive && dialog.value && !dialog.value.contains(e.target as Node)) focusDialog()
}
onMounted(() => {
  window.addEventListener('keydown', onKey, props.exclusive)
  if (props.exclusive) {
    document.addEventListener('focusin', onFocus)
    void nextTick(focusDialog)
  }
})
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKey, props.exclusive)
  document.removeEventListener('focusin', onFocus)
})
</script>

<template>
  <Teleport to="body">
    <div class="anim-fade fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-6 backdrop-blur-sm" @mousedown.self="!exclusive && emit('close')">
      <div
        ref="dialog"
        tabindex="-1"
        class="card anim-pop flex max-h-full max-w-full flex-col overflow-hidden shadow-[var(--shadow-pop)]"
        :class="[large ? 'dialog-large' : `dialog-${size}`, { 'dialog-compact': compact }]"
        role="dialog"
        aria-modal="true"
        :aria-label="title"
      >
        <header class="flex items-center justify-between border-b border-line px-4 py-3">
          <h2 class="text-[15px] font-semibold">{{ title }}</h2>
          <button v-if="!exclusive" class="btn btn-ghost btn-icon" :aria-label="t.common.closeLabel" @click="emit('close')"><X :size="16" /></button>
        </header>
        <div class="min-h-0 flex-1" :class="large ? 'flex flex-col' : 'overflow-y-auto p-4'"><slot /></div>
        <footer v-if="$slots.footer" class="flex flex-wrap justify-end gap-2 border-t border-line px-4 py-3"><slot name="footer" /></footer>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
.dialog-sm {
  width: clamp(400px, 32vw, 680px);
}
.dialog-md {
  width: clamp(540px, 46vw, 1040px);
}
.dialog-lg {
  width: clamp(760px, 70vw, 1500px);
}
.dialog-large {
  width: min(1700px, 94vw);
  height: 90vh;
}
.dialog-large.dialog-compact {
  height: auto;
  max-height: min(90vh, 100%);
}
</style>
