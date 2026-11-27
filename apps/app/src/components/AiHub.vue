<script setup lang="ts">
import { ArrowRight, Cable, FileWarning, Hammer, PackageOpen } from '@lucide/vue'
import { computed, onMounted, ref } from 'vue'
import { getAiSettings } from '../api/commands'
import type { AiSettings } from '../api/types'
import { language } from '../i18n'
import { aiHub } from '../i18n/aiHub'

defineProps<{ projectName?: string }>()
const text = computed(() => aiHub[language.value])
const settings = ref<AiSettings>()
const settingsState = ref<'loading' | 'loaded' | 'error'>('loading')
onMounted(async () => {
  try {
    settings.value = await getAiSettings()
    settingsState.value = 'loaded'
  } catch {
    settingsState.value = 'error'
  }
})
const connectionDetail = computed(() => {
  if (settingsState.value === 'loading') return text.value.loading
  if (settingsState.value === 'error') return text.value.unavailable
  return settings.value?.configured && settings.value.model ? `${text.value.model}: ${settings.value.model}` : text.value.notConfigured
})
</script>

<template>
  <nav class="hub" :aria-label="language === 'ru' ? 'Инструменты нейросети' : 'AI tools'">
    <RouterLink class="tile create" :to="{ name: 'ai', hash: '#create' }" data-ai-entry="create">
      <div class="tile-copy">
        <span class="tile-icon"><Hammer :size="20" aria-hidden="true" /></span>
        <h2>{{ text.create }}</h2>
        <p>{{ text.createDetail }}</p>
      </div>
      <div class="workbench" aria-hidden="true">
        <svg viewBox="0 0 220 150" fill="none">
          <path class="bench-top" d="M25 76 103 31l88 51-78 45z" />
          <path class="bench-left" d="m25 76 88 51v17L25 93z" />
          <path class="bench-right" d="m113 127 78-45v17l-78 45z" />
          <path class="grid-line" d="m51 61 88 51M77 46l88 51M54 93l78-45M83 110l78-45" />
          <path class="block-top" d="m88 44 22-13 22 13-22 13z" />
          <path class="block-left" d="m88 44 22 13v25L88 69z" />
          <path class="block-right" d="m110 57 22-13v25l-22 13z" />
          <path class="grid-line" stroke-dasharray="3 3" d="M110 24V8m-23 25V20m46 14V20" />
          <path class="grid-line" d="m99 15 11-6 11 6-11 6z" />
        </svg>
      </div>
      <ArrowRight class="arrow" :size="19" aria-hidden="true" />
    </RouterLink>

    <RouterLink class="tile port" :to="{ name: 'ai', hash: '#port' }" data-ai-entry="port">
      <span class="tile-icon"><PackageOpen :size="20" aria-hidden="true" /></span>
      <div class="tile-copy"><h2>{{ text.port }}</h2><p>{{ text.portDetail }}</p></div>
      <ArrowRight class="arrow" :size="19" aria-hidden="true" />
    </RouterLink>
    <RouterLink class="tile crash" :to="{ name: 'ai', hash: '#crash' }" data-ai-entry="crash">
      <span class="tile-icon"><FileWarning :size="20" aria-hidden="true" /></span>
      <div class="tile-copy"><h2>{{ text.crash }}</h2><p>{{ text.crashDetail }}</p></div>
      <ArrowRight class="arrow" :size="19" aria-hidden="true" />
    </RouterLink>
    <RouterLink class="tile utility connection" :to="{ name: 'ai', hash: '#connection' }" data-ai-entry="connection">
      <span class="tile-icon"><Cable :size="20" aria-hidden="true" /></span>
      <div class="tile-copy"><h2>{{ text.connection }}</h2><p>{{ connectionDetail }}</p></div>
      <ArrowRight class="arrow" :size="19" aria-hidden="true" />
    </RouterLink>
    <RouterLink v-if="projectName" class="continue" data-ai-entry="workshop" :to="{ name: 'ai', hash: '#workshop' }">
      <span>{{ text.continue }} <strong>{{ projectName }}</strong></span><ArrowRight :size="17" aria-hidden="true" />
    </RouterLink>
  </nav>
</template>

<style scoped>
.hub { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: .75rem; }
.tile { position: relative; display: flex; min-width: 0; gap: .85rem; align-items: flex-start; padding: 1.15rem; border: 1px solid var(--c-line); border-radius: .8rem; background: var(--c-surface); color: var(--c-fg); text-decoration: none; transition: border-color .15s, background-color .15s; }
.tile:hover { border-color: var(--c-accent); background: var(--c-raised); }
.tile:focus-visible, .continue:focus-visible { outline: 2px solid var(--c-accent); outline-offset: 3px; }
.tile-copy { min-width: 0; flex: 1; }
.tile h2 { margin: 0; font-size: 1rem; font-weight: 700; line-height: 1.3; overflow-wrap: anywhere; }
.tile p { margin: .35rem 0 0; color: var(--c-muted); font-size: .84rem; line-height: 1.45; overflow-wrap: anywhere; }
.tile-icon { display: grid; flex: none; place-items: center; width: 2.35rem; height: 2.35rem; color: var(--c-accent); background: color-mix(in srgb, var(--c-accent) 12%, var(--c-surface)); border: 1px solid color-mix(in srgb, var(--c-accent) 22%, var(--c-line)); border-radius: .55rem; }
.arrow { flex: none; margin-left: auto; color: var(--c-muted); }
.create { grid-column: span 2; grid-row: span 2; flex-direction: column; min-height: 19rem; background: color-mix(in srgb, var(--c-accent) 6%, var(--c-surface)); }
.create .tile-copy { flex: none; }
.create .tile-icon { margin-bottom: 1rem; }
.create h2 { font-size: 1.4rem; }
.create .arrow { position: absolute; right: 1.15rem; bottom: 1.15rem; }
.workbench { align-self: center; width: min(100%, 15rem); margin: auto 0 0; }
.workbench svg { width: 100%; height: auto; }
.bench-top { fill: color-mix(in srgb, var(--c-accent) 14%, var(--c-raised)); stroke: var(--c-accent); stroke-opacity: .55; }
.bench-left { fill: color-mix(in srgb, var(--c-accent) 16%, var(--c-surface)); stroke: var(--c-line); }
.bench-right { fill: color-mix(in srgb, var(--c-accent) 25%, var(--c-surface)); stroke: var(--c-line); }
.grid-line { stroke: var(--c-accent); stroke-opacity: .45; }
.block-top { fill: color-mix(in srgb, var(--c-accent) 55%, var(--c-surface)); }
.block-left { fill: color-mix(in srgb, var(--c-accent) 28%, var(--c-surface)); }
.block-right { fill: color-mix(in srgb, var(--c-accent) 42%, var(--c-surface)); }
.port, .crash { grid-column: span 2; align-items: center; }
.utility { grid-column: 1 / -1; align-items: center; }
.continue { grid-column: 1 / -1; display: flex; justify-content: space-between; align-items: center; gap: 1rem; padding: .8rem 1rem; color: var(--c-accent); border: 1px solid var(--c-line); border-radius: .7rem; text-decoration: none; overflow-wrap: anywhere; }
.continue strong { color: var(--c-fg); margin-left: .35rem; }
.continue:hover { background: var(--c-raised); }
@media (max-width: 640px) {
  .hub { grid-template-columns: repeat(2, minmax(0, 1fr)); }
  .create { display: grid; grid-template-columns: minmax(0, 1fr) minmax(3.5rem, .46fr); grid-row: auto; align-items: center; min-height: 10rem; }
  .create .tile-icon { margin-bottom: .7rem; }
  .create .arrow { bottom: auto; top: 1rem; right: 1rem; }
  .workbench { width: 100%; margin: 1rem 0 0; }
}
@media (max-width: 420px) { .tile { padding: 1rem; } }
@media (prefers-reduced-motion: reduce) { .tile { transition: none; } }
</style>
