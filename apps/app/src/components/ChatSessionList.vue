<script setup lang="ts">
import { Ellipsis, FileText, History, MessageSquarePlus, Pencil, Plus, Trash2, Wrench } from '@lucide/vue'
import { computed, ref, watch } from 'vue'
import type { SessionSummary } from '../api/chatSessions'
import { language } from '../i18n'
import { chatText } from '../i18n/chat'

const props = defineProps<{ sessions: readonly SessionSummary[]; active: string | null; locked: boolean; compact?: boolean }>()
const emit = defineEmits<{ open: [id: string]; create: []; rename: [row: SessionSummary]; remove: [row: SessionSummary]; freshCrash: [row: SessionSummary] }>()
const labels = computed(() => chatText[language.value])
const query = ref(''), menu = ref<string | null>(null)
const rows = computed(() => props.sessions.filter(s => s.title.toLocaleLowerCase().includes(query.value.trim().toLocaleLowerCase())))
const date = computed(() => new Intl.DateTimeFormat(language.value, { month: 'short', day: 'numeric' }))
const time = computed(() => new Intl.DateTimeFormat(language.value, { hour: '2-digit', minute: '2-digit' }))
function when(value: string) {
  const stamp = new Date(value)
  return (stamp.toDateString() === new Date().toDateString() ? time.value : date.value).format(stamp)
}
watch(() => props.active, () => { menu.value = null })
</script>

<template>
  <nav class="flex min-h-0 flex-1 flex-col gap-3 p-3" :aria-label="labels.history" @keydown.esc="menu = null">
    <h2 v-if="!compact" class="flex items-center gap-2 px-1 text-sm font-semibold"><History :size="16" class="text-muted" aria-hidden="true" />{{ labels.history }}</h2>
    <button type="button" class="btn btn-primary w-full" :disabled="locked" @click="query = ''; emit('create')"><Plus :size="16" aria-hidden="true" />{{ labels.newChat }}</button>
    <input v-if="sessions.length > 4 || query" v-model="query" class="input w-full text-sm" :placeholder="labels.findChat" :aria-label="labels.findChat" />
    <ul class="min-h-0 flex-1 space-y-1 overflow-y-auto" :class="compact && 'max-h-[55dvh]'">
      <li v-for="s in rows" :key="s.id" class="rounded-lg border" :class="active === s.id ? 'border-line bg-raised' : 'border-transparent'">
        <div class="flex items-center gap-1">
          <button type="button" class="min-w-0 flex-1 rounded-md px-2 py-2 text-left hover:bg-hover" :aria-current="active === s.id ? 'true' : undefined" :disabled="locked" :title="s.title" @click="menu = null; emit('open', s.id)">
            <span class="block truncate text-sm font-medium">{{ s.title }}</span>
            <span class="mt-1 flex min-w-0 items-center gap-1.5 text-[11px] text-muted"><component :is="s.kind === 'crash' ? FileText : Wrench" :size="12" aria-hidden="true" /><span>{{ s.kind === 'crash' ? labels.diagnosis : labels.mods }}</span><span aria-hidden="true">·</span><time :datetime="s.updatedAt" :title="new Date(s.updatedAt).toLocaleString(language)" class="truncate">{{ when(s.updatedAt) }}</time></span>
          </button>
          <button type="button" class="btn btn-ghost btn-icon mr-1 shrink-0 text-muted" :aria-label="`${labels.actions}: ${s.title}`" :aria-expanded="menu === s.id" :disabled="locked" @click="menu = menu === s.id ? null : s.id"><Ellipsis :size="16" /></button>
        </div>
        <div v-if="menu === s.id" class="mx-1 mb-1 flex flex-col border-t border-line pt-1">
          <button v-if="s.kind === 'crash'" type="button" class="tool w-full text-xs" @click="menu = null; emit('freshCrash', s)"><MessageSquarePlus :size="14" />{{ labels.freshCrash }}</button>
          <button type="button" class="tool w-full text-xs" @click="menu = null; emit('rename', s)"><Pencil :size="14" />{{ labels.rename }}</button>
          <button type="button" class="tool w-full text-xs text-danger" @click="menu = null; emit('remove', s)"><Trash2 :size="14" />{{ labels.deleteChat }}</button>
        </div>
      </li>
      <li v-if="!rows.length" class="px-1 py-2 text-xs text-muted">{{ query ? labels.noMatches : labels.emptyHistory }}</li>
    </ul>
  </nav>
</template>
