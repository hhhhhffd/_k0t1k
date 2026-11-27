<script setup lang="ts">
import { computed, ref } from 'vue'
import { useRouter } from 'vue-router'
import * as api from '../api/commands'
import type { BlockedFile, Instance, LoaderId, LocalResource } from '../api/types'
import { language, t } from '../i18n'
import { checkMigratorFiles } from '../plugins/migrator'
import { useInstancesStore } from '../stores/instances'
import { useTasksStore } from '../stores/tasks'
import { loaderOf, minecraftVersionOf } from '../utils/format'
import { installMigratorCandidate } from '../utils/migrationInstall'
import { clearMigrationDraft, getMigrationDraft, saveMigrationDraft } from '../utils/migrationDraft'
import { openModWorkshop } from '../utils/modWorkshop'
import { migrationStrings } from './migrationStrings'
import LoaderPicker from './LoaderPicker.vue'
import McVersionList from './McVersionList.vue'
import ModalDialog from './ModalDialog.vue'
import MigratorSetup from './MigratorSetup.vue'

const props = defineProps<{ instance: Instance }>()
const emit = defineEmits<{ close: [] }>()
const router = useRouter()
const instances = useInstancesStore()
const tasks = useTasksStore()
const text = computed(() => migrationStrings[language.value])
const saved = getMigrationDraft(props.instance.id)
const savedCopy = saved?.copy && instances.byId(saved.copy.id) ? saved.copy : null
const mc = ref(saved?.minecraftVersion ?? minecraftVersionOf(props.instance))
const originalLoader = loaderOf(props.instance)
const loader = ref<LoaderId | null>(saved?.loader ?? originalLoader?.id ?? null)
const loaderVersion = ref(saved?.loaderVersion ?? originalLoader?.version ?? '')
const phase = ref<'target' | 'review' | 'done'>(saved ? (saved.phase === 'done' && !savedCopy ? 'review' : saved.phase) : 'target')
const busy = ref(false)
const error = ref('')
const mods = ref<LocalResource[]>(saved?.mods ?? [])
type Results = Awaited<ReturnType<typeof checkMigratorFiles>>
const results = ref<Results>(saved?.results ?? [])
const chosen = ref<string[]>(saved?.chosen ?? [])
const copy = ref<Instance | null>(savedCopy)
const installErrors = ref<string[]>(saved?.installErrors ?? [])
const missingDeps = ref<string[]>(saved?.missingDeps ?? [])
const blocked = ref(saved?.blocked ?? 0)
const changed = computed(() => mc.value !== minecraftVersionOf(props.instance) || loader.value !== originalLoader?.id || loaderVersion.value !== originalLoader?.version)
const canCheck = computed(() => !!mc.value && !!loader.value && !!loaderVersion.value && changed.value && !busy.value)
const canCreate = computed(() => !busy.value && results.value.length === mods.value.length && mods.value.every(mod => results.value.filter(r => r.id === mod.fileName && (r.status === 'found' || r.status === 'not_found')).length === 1))

async function review() {
  if (!canCheck.value || !loader.value) return
  clearMigrationDraft(props.instance.id)
  busy.value = true; error.value = ''; phase.value = 'review'; results.value = []; chosen.value = []
  try {
    mods.value = (await api.listLocalResources(props.instance.id, 'mod')).filter(m => m.enabled)
    const target = { minecraftVersion: mc.value, loader: loader.value === 'neoForge' ? 'neoforge' as const : loader.value }
    results.value = await checkMigratorFiles(props.instance.id, mods.value.map(m => ({ id: m.fileName, fileName: m.fileName })), target)
    chosen.value = results.value.filter(r => r.status === 'found').map(r => r.id)
  } catch (e) { error.value = String(e) } finally { busy.value = false }
}
function back() { clearMigrationDraft(props.instance.id); phase.value = 'target'; results.value = []; error.value = '' }
function saveDraft() {
  if (!loader.value || phase.value === 'target') return
  saveMigrationDraft(props.instance.id, {
    minecraftVersion: mc.value, loader: loader.value, loaderVersion: loaderVersion.value,
    phase: phase.value, mods: mods.value, results: results.value, chosen: chosen.value,
    copy: copy.value, installErrors: installErrors.value, missingDeps: missingDeps.value, blocked: blocked.value,
  })
}
function workshop(fileName: string) {
  if (!loader.value || phase.value === 'target') return
  saveDraft()
  const target = { instanceId: props.instance.id, targetInstanceId: copy.value?.id, fileName, minecraftVersion: mc.value, loader: loader.value }
  emit('close'); void openModWorkshop(router, target)
}
async function create() {
  if (!canCreate.value || !loader.value) return
  busy.value = true; error.value = ''; installErrors.value = []; missingDeps.value = []; blocked.value = 0
  try {
    const target = { minecraftVersion: mc.value, loader: loader.value }
    const name = `${props.instance.name} (${mc.value} · ${loader.value})`
    const created = await api.createMigrationCopy(props.instance.id, name, mc.value, { id: loader.value, version: loaderVersion.value })
    instances.upsert(created); copy.value = created
    const blockedFiles: BlockedFile[] = []
    for (const result of results.value) {
      if (result.status !== 'found' || !chosen.value.includes(result.id)) continue
      try {
        const report = await installMigratorCandidate(created.id, result.candidate, target)
        blockedFiles.push(...report.blocked)
        missingDeps.value.push(...report.unresolvedDependencies)
      } catch (e) { installErrors.value.push(`${result.id}: ${String(e)}`) }
    }
    blocked.value = blockedFiles.length
    phase.value = 'done'
    saveDraft()
    tasks.showBlocked(blockedFiles, created.id)
  } catch (e) { error.value = String(e) } finally { busy.value = false }
}
function openCopy() {
  if (!copy.value) return
  const id = copy.value.id
  emit('close'); void router.push({ name: 'instance', params: { id } })
}
</script>

<template>
  <ModalDialog :title="text.title" large @close="!busy && emit('close')">
    <div class="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-4">
      <p class="text-muted">{{ text.description }}</p>
      <template v-if="phase === 'target'">
        <h3 class="font-semibold">{{ text.target }}</h3>
        <div class="flex min-h-[20rem] flex-1 flex-col gap-3 lg:flex-row">
          <McVersionList v-model="mc" />
          <LoaderPicker v-model:loader="loader" v-model:loader-version="loaderVersion" :mc-version="mc" loaders-only />
        </div>
        <p v-if="!changed" class="text-muted">{{ text.choose }}</p>
      </template>
      <template v-else-if="phase === 'review'">
        <p v-if="busy" role="status">{{ text.checking }}</p>
        <p v-else-if="!mods.length && !error" class="text-muted">{{ text.noMods }}</p>
        <ul class="flex flex-col gap-2">
          <li v-for="result in results" :key="result.id" class="rounded-lg border border-line bg-raised p-3">
            <div class="flex flex-wrap items-center gap-2">
              <label v-if="result.status === 'found'" class="flex min-w-0 items-center gap-2"><input v-model="chosen" type="checkbox" :value="result.id" /><strong class="break-all">{{ result.id }}</strong></label>
              <strong v-else class="break-all">{{ result.id }}</strong>
              <span class="text-muted">{{ text[result.status] }}</span>
            </div>
            <p v-if="result.status === 'found'" class="mt-1 break-all text-muted">{{ result.candidate.fileName }} · {{ result.candidate.platform }}</p>
            <p v-else-if="result.status === 'not_found' || result.status === 'check_failed'" class="mt-1 break-words text-muted">{{ result.reason }}</p>
            <button v-if="result.status === 'not_found'" class="btn mt-2" @click="workshop(result.id)">{{ text.workshop }}</button>
          </li>
        </ul>
        <MigratorSetup v-if="results.some(r => r.status === 'disabled')" :disabled="busy" @busy="busy = $event" @ready="review" />
        <p v-if="!busy && results.some(r => r.status === 'disabled' || r.status === 'check_failed')" class="text-warn">{{ text.pending }}</p>
        <p v-if="!busy && results.some(r => r.status === 'not_found')" class="text-muted">{{ text.onlyMissing }}</p>
      </template>
      <template v-else>
        <h3 class="font-semibold">{{ text.done }}: {{ copy?.name }}</h3>
        <template v-if="results.some(r => r.status === 'not_found')">
          <p class="text-muted">{{ text.nextMissing }}</p>
          <ul class="flex flex-col gap-2">
            <li v-for="result in results.filter(r => r.status === 'not_found')" :key="result.id" class="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-line bg-raised p-3">
              <span class="break-all font-medium">{{ result.id }}</span>
              <button class="btn" @click="workshop(result.id)">{{ text.workshop }}</button>
            </li>
          </ul>
        </template>
        <p v-if="blocked" class="text-warn">{{ text.blocked }}: {{ blocked }}</p>
        <div v-if="missingDeps.length" class="text-warn">{{ text.unresolved }}: {{ missingDeps.join(', ') }}</div>
        <ul v-if="installErrors.length" role="alert" class="text-danger"><li v-for="item in installErrors" :key="item" class="break-words">{{ text.installError }}: {{ item }}</li></ul>
      </template>
      <p v-if="error" role="alert" class="break-words text-danger">{{ error }}</p>
    </div>
    <template #footer>
      <button class="btn" :disabled="busy" @click="emit('close')">{{ t.common.close }}</button>
      <template v-if="phase === 'target'"><button class="btn btn-primary" :disabled="!canCheck" @click="review">{{ text.review }}</button></template>
      <template v-else-if="phase === 'review'">
        <button class="btn" :disabled="busy" @click="back">{{ text.back }}</button>
        <button v-if="error || results.some(r => r.status === 'check_failed')" class="btn" :disabled="busy" @click="review">{{ text.retry }}</button>
        <button class="btn btn-primary" :disabled="!canCreate || !!error" @click="create">{{ busy ? text.creating : text.create }}</button>
      </template>
      <button v-else class="btn btn-primary" @click="openCopy">{{ text.open }}</button>
    </template>
  </ModalDialog>
</template>
