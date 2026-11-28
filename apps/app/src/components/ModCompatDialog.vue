<script setup lang="ts">
import { AlertTriangle, Check, Download, LoaderCircle, Minus } from '@lucide/vue'
import { computed, ref } from 'vue'
import { useRouter } from 'vue-router'
import { t } from '../i18n'
import { dependencyName, dependencyTask, needsOf, useModCompatStore } from '../stores/modCompat'
import { useTasksStore } from '../stores/tasks'
import { migrationStrings } from '../utils/migrationStrings'
import { openModWorkshop } from '../utils/modWorkshop'
import type { MigrationOption } from '../stores/modCompat'
import ModalDialog from './ModalDialog.vue'
import MigratorSetup from './MigratorSetup.vue'

const modCompat = useModCompatStore()
const tasks = useTasksStore()
const router = useRouter()
const setupBusy = ref(false)
function closePrompt() { if (!setupBusy.value) modCompat.closePrompt() }
const migrationText = computed(migrationStrings)
const messageWarning = computed(() => !!modCompat.prompt && (requirements.value.length > 0 || modCompat.prompt.migration.some((option) => option.status === 'partial') || modCompat.prompt.message?.startsWith(migrationText.value.noInstall)))
function workshop(option: MigrationOption) {
  const prompt = modCompat.prompt
  if (!prompt?.migrationLoader) return
  void openModWorkshop(router, { instanceId: prompt.instanceId, fileName: option.fileName, path: option.path, minecraftVersion: prompt.minecraftVersion, loader: prompt.migrationLoader, loaderVersion: prompt.migrationLoaderVersion })
  modCompat.closePrompt()
}
const requirements = computed(() => [...new Set(modCompat.prompt?.mods.flatMap((mod) => mod.dependencies.map((dep) => dependencyName(dep.id))))])
const title = computed(() => modCompat.prompt?.mode === 'add' ? t.modCompat.addTitle : modCompat.prompt?.mode === 'repair' ? t.modCompat.repairTitle : t.modCompat.title)
const stage = computed(() => {
  const prompt = modCompat.prompt
  const task = prompt && tasks.tasks.find((event) => event.task === dependencyTask(prompt.instanceId))
  return task && !task.finished && !task.error ? task.stage : t.modCompat.downloading
})
</script>

<template>
  <ModalDialog v-if="modCompat.prompt" :title="title" size="md" @close="closePrompt">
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
      <section v-if="modCompat.prompt.migration.length" class="rounded-lg border border-line p-3">
        <h3 class="font-medium">{{ migrationText.heading }}</h3>
        <ul class="max-h-52 divide-y divide-line overflow-y-auto">
          <li v-for="option in modCompat.prompt.migration" :key="option.id" class="flex flex-wrap items-center justify-between gap-2 py-2">
            <div class="min-w-0">
              <p class="break-all font-mono text-[12px]">{{ option.fileName }}</p>
              <p class="text-[12px] text-muted">{{ option.status === 'checking' ? migrationText.checking : option.status === 'found' ? migrationText.found : option.status === 'not_found' ? migrationText.missing : option.status === 'disabled' ? migrationText.disabled : option.status === 'installed' ? migrationText.installed : option.status === 'partial' ? migrationText.partial : migrationText.failed }}</p>
              <p v-if="option.status === 'found' && option.candidate" class="break-all text-[12px] text-muted">{{ option.candidate.fileName }}</p>
              <p v-if="option.reason && option.status === 'check_failed'" class="break-words text-[12px] text-muted">{{ option.reason }}</p>
            </div>
            <button v-if="option.status === 'found'" class="btn" :disabled="setupBusy || modCompat.prompt.migrationBusy || modCompat.prompt.downloading" @click="modCompat.installMigration(option)">{{ migrationText.install }}</button>
            <button v-else-if="option.status === 'not_found'" class="btn" :disabled="setupBusy || modCompat.prompt.migrationBusy || modCompat.prompt.downloading" @click="workshop(option)">{{ migrationText.workshop }}</button>
          </li>
        </ul>
        <MigratorSetup v-if="modCompat.prompt.migration.some((option) => option.status === 'disabled')" class="mt-2" :disabled="modCompat.prompt.migrationBusy || modCompat.prompt.downloading" @busy="setupBusy = $event" @ready="modCompat.checkMigration" />
        <button v-if="modCompat.prompt.migration.some((option) => option.status === 'check_failed')" class="btn mt-2" :disabled="setupBusy || modCompat.prompt.migrationBusy || modCompat.prompt.downloading" @click="modCompat.checkMigration">{{ migrationText.retry }}</button>
      </section>
      <div v-if="modCompat.prompt.downloading || modCompat.prompt.migrationBusy" class="rounded-lg border border-accent/30 bg-accent/10 p-3" role="status">
        <p class="flex items-center gap-2 font-medium text-accent"><LoaderCircle :size="15" class="shrink-0 motion-safe:animate-spin" />{{ stage }}</p>
        <p v-if="modCompat.prompt.downloading" class="mt-1 text-[12px] text-muted">{{ t.modCompat.backgroundHint }}</p>
      </div>
      <p v-else-if="modCompat.prompt.error" role="alert" class="selectable flex items-start gap-2 break-words text-[12px] text-danger">
        <AlertTriangle :size="15" class="shrink-0" /><span><strong>{{ t.modCompat.downloadFailed }}.</strong> {{ modCompat.prompt.error }}</span>
      </p>
      <p v-else-if="modCompat.prompt.message" role="status" class="flex items-start gap-2 break-words text-[12px] text-muted">
        <component :is="messageWarning ? AlertTriangle : Check" :size="15" class="shrink-0" :class="messageWarning ? 'text-warn' : 'text-ok'" />{{ modCompat.prompt.message }}
      </p>
    </div>
    <template #footer>
      <button v-if="setupBusy || modCompat.prompt.migrationBusy" class="btn" disabled>{{ t.modCompat.downloading }}</button>
      <button v-else-if="modCompat.prompt.downloading" class="btn" @click="modCompat.closePrompt"><Minus :size="15" />{{ t.modCompat.background }}</button>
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
