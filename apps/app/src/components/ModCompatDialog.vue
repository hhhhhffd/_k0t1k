<script setup lang="ts">
import { AlertTriangle, Check, Download, LoaderCircle, Minus } from '@lucide/vue'
import { computed } from 'vue'
import { t } from '../i18n'
import { dependencyName, dependencyTask, needsOf, useModCompatStore } from '../stores/modCompat'
import { useTasksStore } from '../stores/tasks'
import ModalDialog from './ModalDialog.vue'

const modCompat = useModCompatStore()
const tasks = useTasksStore()
const requirements = computed(() => [...new Set(modCompat.prompt?.mods.flatMap((mod) => mod.dependencies.map((dep) => dependencyName(dep.id))))])
const title = computed(() => modCompat.prompt?.mode === 'add' ? t.modCompat.addTitle : modCompat.prompt?.mode === 'repair' ? t.modCompat.repairTitle : t.modCompat.title)
const stage = computed(() => {
  const prompt = modCompat.prompt
  const task = prompt && tasks.tasks.find((event) => event.task === dependencyTask(prompt.instanceId))
  return task && !task.finished && !task.error ? task.stage : t.modCompat.downloading
})
</script>

<template>
  <ModalDialog v-if="modCompat.prompt" :title="title" size="md" @close="modCompat.closePrompt">
    <div class="flex flex-col gap-3">
      <p class="text-muted">{{ (modCompat.prompt.mode === 'add' ? t.modCompat.addText : modCompat.prompt.mode === 'repair' ? t.modCompat.repairText : t.modCompat.text)(modCompat.prompt.minecraftVersion) }}</p>
      <div v-if="requirements.length" class="rounded-lg border border-line bg-raised px-3 py-2.5">
        <p class="mb-1.5 font-medium">{{ t.modCompat.dependencyList }}</p>
        <ul class="flex max-h-28 flex-wrap gap-1.5 overflow-y-auto">
          <li v-for="name in requirements" :key="name" class="badge max-w-full break-all">{{ name }}</li>
        </ul>
      </div>
      <details v-if="modCompat.prompt.mods.length" :open="!requirements.length" class="text-[12px]">
        <summary class="cursor-pointer py-1 text-muted">{{ t.modCompat.affectedFiles(modCompat.prompt.mods.length) }}</summary>
        <ul class="selectable mt-1 max-h-48 divide-y divide-line overflow-y-auto">
          <li v-for="mod in modCompat.prompt.mods" :key="mod.fileName" class="px-1 py-2">
            <span class="break-all font-mono font-semibold">{{ mod.fileName }}</span>
            <p class="mt-0.5 break-words text-warn">{{ needsOf(mod) }}</p>
          </li>
        </ul>
      </details>
      <div v-if="modCompat.prompt.downloading" class="rounded-lg border border-accent/30 bg-accent/10 p-3" role="status">
        <p class="flex items-center gap-2 font-medium text-accent"><LoaderCircle :size="15" class="shrink-0 motion-safe:animate-spin" />{{ stage }}</p>
        <p class="mt-1 text-[12px] text-muted">{{ t.modCompat.backgroundHint }}</p>
      </div>
      <p v-else-if="modCompat.prompt.error" role="alert" class="selectable flex items-start gap-2 break-words text-[12px] text-danger">
        <AlertTriangle :size="15" class="shrink-0" /><span><strong>{{ t.modCompat.downloadFailed }}.</strong> {{ modCompat.prompt.error }}</span>
      </p>
      <p v-else-if="modCompat.prompt.message" role="status" class="flex items-start gap-2 break-words text-[12px] text-muted">
        <component :is="requirements.length ? AlertTriangle : Check" :size="15" class="shrink-0" :class="requirements.length ? 'text-warn' : 'text-ok'" />{{ modCompat.prompt.message }}
      </p>
    </div>
    <template #footer>
      <button v-if="modCompat.prompt.downloading" class="btn" @click="modCompat.closePrompt"><Minus :size="15" />{{ t.modCompat.background }}</button>
      <template v-else>
        <button class="btn" @click="modCompat.closePrompt">{{ modCompat.prompt.mode === 'repair' ? t.common.close : t.common.cancel }}</button>
        <template v-if="modCompat.prompt.mode !== 'repair'">
          <button class="btn" :class="!modCompat.prompt.mods.length ? 'btn-primary' : ''" @click="modCompat.prompt.answer('launch')">{{ modCompat.prompt.mode === 'add' ? t.modCompat.addAnyway : modCompat.prompt.mods.length ? t.modCompat.launchAnyway : t.library.play }}</button>
          <button v-if="modCompat.prompt.mods.length" class="btn" :class="!requirements.length ? 'btn-primary' : ''" @click="modCompat.prompt.answer('disable')">{{ modCompat.prompt.mode === 'add' ? t.modCompat.skipThese : t.modCompat.disableAndLaunch }}</button>
        </template>
        <button v-if="requirements.length" class="btn btn-primary" @click="modCompat.downloadDependencies"><Download :size="15" />{{ t.modCompat.downloadDependencies }}</button>
      </template>
    </template>
  </ModalDialog>
</template>
