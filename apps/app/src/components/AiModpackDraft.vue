<script setup lang="ts">
import { LoaderCircle } from '@lucide/vue'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { getAiSettings, planAiModpack } from '../api/commands'
import type { AiModpackMod, AiModpackPlan, AiSettings, LoaderId } from '../api/types'
import { t } from '../i18n'
import { errorMessage } from '../utils/format'

const props = defineProps<{ minecraftVersion: string; loader: LoaderId | null; loaderVersion: string }>()
const selected = defineModel<AiModpackMod[]>({ required: true })
const phrase = ref('')
const settings = ref<AiSettings>()
const loading = ref(false)
const searching = ref(false)
const error = ref('')
const plan = ref<AiModpackPlan>()
const results = ref<HTMLElement>()
const stale = ref(false)
let revision = 0
const ready = computed(() => !!props.minecraftVersion && !!props.loader && !!props.loaderVersion)

watch([phrase, () => props.minecraftVersion, () => props.loader, () => props.loaderVersion], () => {
  revision++
  error.value = ''
  if (plan.value || searching.value) stale.value = true
  plan.value = undefined
  selected.value = []
}, { flush: 'sync' })

async function refresh() {
  loading.value = true
  error.value = ''
  try { settings.value = await getAiSettings() }
  catch (cause) { settings.value = undefined; error.value = errorMessage(cause) }
  finally { loading.value = false }
}
onMounted(refresh)
onBeforeUnmount(() => { revision++; selected.value = [] })

async function search() {
  if (!settings.value?.configured || !ready.value || !phrase.value.trim() || searching.value || !props.loader) return
  const current = revision
  searching.value = true
  stale.value = false
  error.value = ''
  plan.value = undefined
  selected.value = []
  try {
    const loader = props.loader === 'neoForge' ? 'neoforge' : props.loader
    const result = await planAiModpack(settings.value.destination, settings.value.model, phrase.value.trim(), props.minecraftVersion, loader)
    if (current !== revision) return
    plan.value = result
    selected.value = [...result.mods]
    stale.value = false
    await nextTick()
    results.value?.focus({ preventScroll: true })
    results.value?.scrollIntoView({ block: 'start' })
  } catch (cause) { if (current === revision) error.value = errorMessage(cause) }
  finally { searching.value = false }
}
function toggle(mod: AiModpackMod, checked: boolean) {
  selected.value = checked ? [...selected.value, mod] : selected.value.filter((item) => item.versionId !== mod.versionId)
}
</script>

<template>
  <div class="flex shrink-0 flex-col gap-2 border-t border-line pt-3">
    <label for="ai-pack-phrase" class="label">{{ t.aiPack.description }}</label>
    <textarea id="ai-pack-phrase" v-model="phrase" class="input min-h-20 resize-y" :placeholder="t.aiPack.example" maxlength="400" />
    <p v-if="!ready" class="text-muted">{{ t.aiPack.choose }}</p>
    <p v-if="loading" class="text-muted" role="status">{{ t.common.loading }}</p>
    <template v-else-if="settings?.configured">
      <p class="break-all text-muted">{{ t.aiPack.destination }}: {{ settings.destination }} · {{ settings.model }}</p>
      <button class="btn self-start" :disabled="!ready || !phrase.trim() || searching" @click="search"><LoaderCircle v-if="searching" :size="14" class="motion-safe:animate-spin" aria-hidden="true" />{{ searching ? t.common.loading : t.aiPack.send }}</button>
    </template>
    <template v-else>
      <p class="text-muted">{{ t.aiPack.configure }}</p>
      <button class="btn self-start" @click="refresh">{{ t.aiPack.refresh }}</button>
    </template>
    <p v-if="error" class="break-words text-danger" role="alert">{{ t.ai.error }}: {{ error }} <button v-if="settings?.configured" class="underline" :disabled="loading || searching" @click="refresh">{{ t.aiPack.refresh }}</button></p>
    <p v-if="stale" class="text-warn" role="status">{{ t.aiPack.stale }}</p>
    <div v-if="plan" ref="results" role="region" :aria-label="t.aiPack.results" tabindex="-1" class="flex flex-col gap-2 rounded-md border border-line bg-surface p-3">
      <p class="text-muted">{{ t.aiPack.compatibility }}</p>
      <p v-if="!plan.mods.length" class="text-muted">{{ t.aiPack.empty }}</p>
      <template v-else>
        <p class="label">{{ t.aiPack.results }}</p>
        <label v-for="mod in plan.mods" :key="mod.versionId" class="flex items-start gap-2 break-words">
          <input type="checkbox" :checked="selected.some((item) => item.versionId === mod.versionId)" @change="toggle(mod, ($event.target as HTMLInputElement).checked)" />
          <span>{{ mod.title }} <span class="text-muted">· {{ mod.versionName }}</span></span>
        </label>
      </template>
      <div v-if="plan.unavailable.length" class="text-warn"><p>{{ t.aiPack.unavailable }}:</p><ul class="list-disc pl-5"><li v-for="item in plan.unavailable" :key="item" class="break-words">{{ item }}</li></ul></div>
    </div>
  </div>
</template>
