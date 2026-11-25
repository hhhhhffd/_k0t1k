<script setup lang="ts">
import { AlignCenter, AlignLeft, AlignRight, Bold, Italic, PaintBucket, Underline } from '@lucide/vue'
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { t } from '../i18n'
import { useSettingsStore } from '../stores/settings'
import { useTasksStore } from '../stores/tasks'
import { cssRgba, editorFontFamily, hexRgba, rgbHex, type TextDraft } from '../utils/screenshotEditor'
import ModalDialog from './ModalDialog.vue'
import SelectMenu from './SelectMenu.vue'

const draft = defineModel<TextDraft>({ required: true })
const emit = defineEmits<{ apply: []; cancel: [] }>()
const settings = useSettingsStore()
const tasks = useTasksStore()
const form = ref<HTMLFormElement | null>(null)
const text = ref<HTMLTextAreaElement | null>(null)
const styles = [{ id: 'bold', icon: Bold }, { id: 'italic', icon: Italic }, { id: 'underline', icon: Underline }] as const
const alignments = [{ id: 'left', icon: AlignLeft }, { id: 'center', icon: AlignCenter }, { id: 'right', icon: AlignRight }] as const
const font = computed({
  get: () => draft.value.textStyle.family ?? 'Arial',
  set: (family: string) => { draft.value.textStyle.family = family },
})
const fonts = computed(() => [...new Set(['Arial', ...(settings.systemFonts ?? []), font.value])].map((family) => ({ value: family, label: family, fontFamily: editorFontFamily(family) })))
const background = computed({
  get: () => draft.value.textStyle.background ? rgbHex(draft.value.textStyle.background) : '#191919',
  set: (value: string) => { draft.value.textStyle.background = hexRgba(value) },
})
const preview = computed(() => ({
  fontFamily: editorFontFamily(font.value),
  fontSize: `${Math.min(48, Math.max(14, draft.value.fontSize / 2))}px`,
  fontWeight: draft.value.textStyle.bold ? 'bold' : 'normal',
  fontStyle: draft.value.textStyle.italic ? 'italic' : 'normal',
  textDecoration: draft.value.textStyle.underline ? 'underline' : 'none',
  textAlign: draft.value.textStyle.align ?? 'left',
  color: draft.value.color,
  backgroundColor: draft.value.textStyle.background ? cssRgba(draft.value.textStyle.background) : undefined,
}))
function sizeChanged(event: Event) {
  const input = event.currentTarget as HTMLInputElement
  if (Number.isFinite(input.valueAsNumber)) draft.value.fontSize = Math.max(8, Math.min(256, Math.round(input.valueAsNumber)))
  input.value = String(draft.value.fontSize)
}
function toggleBackground() {
  draft.value.textStyle.background = draft.value.textStyle.background ? undefined : hexRgba(background.value)
}
function submit() {
  if (draft.value.value.trim()) emit('apply')
}
function textKey(event: KeyboardEvent) {
  if (event.isComposing || event.key !== 'Enter' || event.shiftKey) return
  event.preventDefault()
  if (event.ctrlKey || event.metaKey) {
    const field = text.value!
    field.setRangeText('\n', field.selectionStart, field.selectionEnd, 'end')
    draft.value.value = field.value
  } else submit()
}
function dialogKey(event: KeyboardEvent) {
  const dialog = form.value?.closest('[role="dialog"]')
  if (!dialog || dialog.querySelector('[role="combobox"][aria-expanded="true"]')) return
  if (event.key === 'Escape') {
    event.preventDefault()
    event.stopPropagation()
    emit('cancel')
  } else if (event.key === 'Tab') {
    const controls = [...dialog.querySelectorAll<HTMLElement>('button:enabled, input:enabled, textarea:enabled')]
    const first = controls[0], last = controls[controls.length - 1]
    if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last?.focus() }
    else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first?.focus() }
  }
}
onMounted(() => {
  document.addEventListener('keydown', dialogKey, true)
  void tasks.guard(settings.loadSystemFonts)
  void nextTick(() => { text.value?.focus(); if (draft.value.index !== null) text.value?.select() })
})
onBeforeUnmount(() => document.removeEventListener('keydown', dialogKey, true))
</script>

<template>
  <ModalDialog :title="draft.index === null ? t.editor.addText : t.editor.editText" @close="emit('cancel')">
    <form ref="form" class="flex flex-col gap-3" @submit.prevent="submit">
      <div class="flex flex-wrap items-end gap-2" :aria-label="t.editor.textFormatting" role="group">
        <div class="min-w-36 flex-1">
          <span class="mb-1 block text-xs text-muted">{{ t.editor.fontFamily }}</span>
          <SelectMenu v-model="font" searchable :options="fonts" :aria-label="t.editor.fontFamily" />
        </div>
        <label class="flex w-20 flex-col gap-1 text-xs text-muted">
          {{ t.editor.fontSize }}
          <input class="input" type="number" min="8" max="256" :value="draft.fontSize" @change="sizeChanged" />
        </label>
        <label class="flex flex-col gap-1 text-xs text-muted">
          {{ t.editor.color }}
          <input v-model="draft.color" type="color" class="h-8 w-9 cursor-pointer" />
        </label>
        <div class="flex items-center gap-1">
          <button type="button" class="btn btn-icon" :aria-label="t.editor.textBackground" :title="t.editor.textBackground" :aria-pressed="!!draft.textStyle.background" :class="draft.textStyle.background ? '!bg-accent/15 !text-accent' : ''" @click="toggleBackground"><PaintBucket :size="16" /></button>
          <input v-if="draft.textStyle.background" v-model="background" type="color" class="h-8 w-8 cursor-pointer" :aria-label="t.editor.textBackground" />
        </div>
        <div class="flex gap-0.5 rounded-md border border-line p-0.5">
          <button v-for="item in styles" :key="item.id" type="button" class="btn btn-ghost btn-icon" :aria-label="t.editor[item.id]" :title="t.editor[item.id]" :aria-pressed="!!draft.textStyle[item.id]" :class="draft.textStyle[item.id] ? '!bg-accent/15 !text-accent' : ''" @click="draft.textStyle[item.id] = !draft.textStyle[item.id]">
            <component :is="item.icon" :size="16" />
          </button>
        </div>
        <div class="flex gap-0.5 rounded-md border border-line p-0.5">
          <button v-for="item in alignments" :key="item.id" type="button" class="btn btn-ghost btn-icon" :aria-label="t.editor.textAlign[item.id]" :title="t.editor.textAlign[item.id]" :aria-pressed="(draft.textStyle.align ?? 'left') === item.id" :class="(draft.textStyle.align ?? 'left') === item.id ? '!bg-accent/15 !text-accent' : ''" @click="draft.textStyle.align = item.id">
            <component :is="item.icon" :size="16" />
          </button>
        </div>
      </div>
      <textarea ref="text" v-model="draft.value" class="input h-[min(220px,40vh)] min-h-24 resize-y leading-tight" maxlength="300" :placeholder="t.editor.textPlaceholder" :aria-label="t.editor.text" :style="preview" @keydown="textKey" />
      <div class="flex flex-wrap items-center justify-end gap-2">
        <p class="mr-auto text-xs text-muted">{{ t.editor.textKeys }}</p>
        <button type="button" class="btn" @click="emit('cancel')">{{ t.common.cancel }}</button>
        <button type="submit" class="btn btn-primary" :disabled="!draft.value.trim()">{{ t.editor.applyText }}</button>
      </div>
    </form>
  </ModalDialog>
</template>
