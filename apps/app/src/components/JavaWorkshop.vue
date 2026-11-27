<script setup lang="ts">
import { ArrowUp, Code2, FileCode2, FolderOpen, Hammer, MessageSquare, Plus, Save } from '@lucide/vue'
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import * as api from '../api/commands'
import { javaWorkshop as desk, type JavaDraft, type JavaInput } from '../api/javaWorkshop'
import type { AiSettings, LocalResource, MinecraftVersion } from '../api/types'
import { language, t } from '../i18n'
import { javaWorkshopText } from '../i18n/javaWorkshop'
import { useInstancesStore } from '../stores/instances'
import { errorMessage, LOADER_LABELS, loaderOf, minecraftVersionOf } from '../utils/format'
import { useRatscanStore } from '../stores/ratscan'
import { workshopRequest } from '../utils/modWorkshop'
import AiAnswer from './AiAnswer.vue'
import ConfirmDialog from './ConfirmDialog.vue'
import SelectMenu from './SelectMenu.vue'

const props = defineProps<{ active: boolean; entryMode?: 'new' | 'port' }>()
const emit = defineEmits<{ configure: []; projectChange: [name: string | null] }>()
const strings = computed(() => javaWorkshopText[language.value])
const instances = useInstancesStore()
const project = ref<JavaDraft | null>(null)
const ai = ref<AiSettings>()
const editingTarget = ref(false)
const mode = ref<'new' | 'port'>('new')
const target = ref('')
const modId = ref('')
const modName = ref('')
const installTarget = ref('')
const installChoices = computed(() => instances.instances.filter(i => project.value && minecraftVersionOf(i) === project.value.minecraft && loaderOf(i)?.id === 'fabric' && !loaderOf(i)?.disabled && instances.stateOf(i.id) === 'stopped').map(i => ({ value: i.id, label: i.name })))
const sourceInstance = ref('')
const sourceFile = ref('')
const external = ref(false)
const mods = ref<LocalResource[]>([])
const versions = ref<MinecraftVersion[]>([])
const busy = ref(false)
const message = ref('')
const task = ref('')
const diagnostics = ref(false)
const error = ref('')
const notice = ref('')
const confirm = ref<'replace' | 'clear' | 'sources' | 'install' | null>(null)
const matchingInstall = computed(() => installChoices.value.find(i => i.value === installTarget.value))
const logEnd = ref<HTMLElement>()
const selecting = computed(() => !project.value || editingTarget.value)
const blockedLoader = computed(() => workshopRequest.value?.loader && workshopRequest.value.loader !== 'fabric' ? LOADER_LABELS[workshopRequest.value.loader] : '')
const targets = computed(() => [...new Set([target.value, ...versions.value.filter(v => v.type === 'release').map(v => v.version)].filter(Boolean))].map(value => ({ value, label: value })))
const instanceOptions = computed(() => [{ value: '', label: strings.value.fromFile }, ...instances.instances.map(i => ({ value: i.id, label: i.name }))])
const fileOptions = computed(() => [...new Set([sourceFile.value, ...mods.value.map(mod => mod.fileName)].filter(Boolean))].map(value => ({ value, label: value })))
const invalidId = computed(() => !!modId.value.trim() && !/^[a-z][a-z0-9_-]{1,63}$/.test(modId.value.trim()))
const canStart = computed(() => api.isTauri && !!target.value && !blockedLoader.value && (mode.value === 'new' ? !invalidId.value : external.value || !sourceInstance.value || !!sourceFile.value))

watch(() => [props.active, props.entryMode] as const, ([visible, entry], previous) => {
  if (!visible) { confirm.value = null; return }
  if (!entry) {
    if (project.value && !workshopRequest.value) editingTarget.value = false
    return
  }
  if (previous?.[0] && previous[1] === entry) return
  workshopRequest.value = null
  sourceInstance.value = ''; sourceFile.value = ''; external.value = false
  mode.value = entry
  editingTarget.value = true
}, { immediate: true })
watch(() => props.active, async visible => {
  if (!visible || !api.isTauri) return
  try { ai.value = await api.getAiSettings() } catch (cause) { ai.value = undefined; error.value = errorMessage(cause) }
})
watch(workshopRequest, request => {
  if (!request) return
  installTarget.value = request.targetInstanceId ?? request.instanceId
  sourceInstance.value = request.instanceId
  sourceFile.value = request.fileName ?? ''
  external.value = !!request.path
  target.value = request.minecraftVersion
  mode.value = request.fileName ? 'port' : 'new'
  editingTarget.value = true
}, { immediate: true })
watch(sourceInstance, async (id, _previous, onCleanup) => {
  mods.value = []
  if (!id || !api.isTauri) return
  let active = true
  onCleanup(() => { active = false })
  try { const found = await api.listLocalResources(id, 'mod'); if (active) mods.value = found }
  catch (cause) { if (active) error.value = errorMessage(cause) }
}, { immediate: true })
function changeInstance(id: string) { sourceInstance.value = id; sourceFile.value = ''; external.value = false }
function standalone() { workshopRequest.value = null; sourceInstance.value = ''; sourceFile.value = ''; external.value = false; mode.value = 'new'; editingTarget.value = true }
async function run(action: () => Promise<void>) {
  if (busy.value) return
  busy.value = true; error.value = ''; notice.value = ''
  try { await action() } catch (cause) { error.value = errorMessage(cause) } finally { busy.value = false }
}
onMounted(() => run(async () => {
  if (!api.isTauri) return
  project.value = await desk.status()
  emit('projectChange', project.value?.name ?? null)
  ai.value = await api.getAiSettings()
  versions.value = await api.listMinecraftVersions()
  if (!target.value) target.value = project.value?.minecraft ?? versions.value.find(v => v.recommended)?.version ?? versions.value.find(v => v.type === 'release')?.version ?? ''
}))
function start() {
  if (!canStart.value) return
  confirm.value = null
  void run(async () => {
    const id = mode.value === 'new' ? modId.value.trim() || `mod_${crypto.randomUUID().slice(0, 8)}` : ''
    const input: JavaInput = mode.value === 'new' ? { kind: 'new', id, name: modName.value.trim() || id } : sourceInstance.value && !external.value
      ? { kind: 'installed', instanceId: sourceInstance.value, fileName: sourceFile.value }
      : { kind: 'pickJar', ...(external.value ? { expectedName: sourceFile.value, grantedPath: workshopRequest.value?.path } : {}) }
    const result = await desk.start(project.value?.revision ?? null, target.value, input)
    if (result) {
      project.value = result; editingTarget.value = false; diagnostics.value = false; workshopRequest.value = null
      emit('projectChange', result.name)
      message.value = task.value.trim() || (!result.imported ? '' : language.value === 'ru'
        ? `Перенеси ${result.name} на Fabric для Minecraft ${result.minecraft}. Сохрани поведение мода и объясни изменения.`
        : `Port ${result.name} to Fabric for Minecraft ${result.minecraft}. Preserve the mod's behavior and explain the changes.`)
      task.value = ''
    }
  })
}
function sources() {
  confirm.value = null
  void run(async () => { const next = await desk.sources(project.value!.revision); if (next) project.value = next })
}
function ask() {
  const cfg = ai.value, current = project.value, prompt = message.value.trim()
  if (!cfg?.configured || !prompt || !current?.files.length || current.proposal.length) return
  void run(async () => {
    project.value = await desk.ask(current.revision, cfg.destination, cfg.model, prompt, diagnostics.value)
    message.value = ''; diagnostics.value = false
    await nextTick(); logEnd.value?.scrollIntoView({ block: 'nearest' })
  })
}
function prepareRepair() {
  message.value = language.value === 'ru'
    ? 'Исправь ошибки компилятора из приложенного вывода. Сохрани назначение мода, его класс и пакет.'
    : 'Fix the compiler errors in the attached diagnostics. Preserve the mod’s behavior, class and package.'
  diagnostics.value = true
  logEnd.value?.querySelector('textarea')?.focus()
}
function review(apply: boolean) { void run(async () => { project.value = await desk.review(project.value!.revision, apply) }) }
function recover() { void run(async () => { const next = await desk.recover(project.value!.revision); if (next) project.value = next }) }
function install() {
  confirm.value = null
  const id = matchingInstall.value?.value
  if (!id) return
  void run(async () => {
    const file = await desk.install(project.value!.revision, id)
    useRatscanStore().scanAdded(id, [file]); notice.value = `${t.instance.installedVersion}: ${file}`
  })
}
function build() { void run(async () => { const next = await desk.build(project.value!.revision); if (next) project.value = next }) }
function saveJar() { void run(async () => { if (await desk.export(project.value!.revision)) notice.value = strings.value.saved }) }
function clear() { confirm.value = null; void run(async () => { await desk.clear(project.value!.revision); project.value = null; emit('projectChange', null); message.value = ''; diagnostics.value = false; standalone() }) }
</script>

<template>
  <section class="flex min-w-0 flex-col gap-4" :aria-label="strings.title">
    <div v-if="selecting" class="grid min-w-0 items-start gap-4 lg:grid-cols-[minmax(0,2fr)_minmax(15rem,1fr)]">
      <div class="card flex min-w-0 flex-col gap-4 p-4 sm:p-5">
        <div class="flex flex-wrap gap-2" role="group" :aria-label="strings.taskType">
          <button class="btn" :aria-pressed="mode === 'new'" :class="mode === 'new' && 'btn-primary'" :disabled="busy" @click="mode = 'new'"><Plus :size="16" />{{ strings.new }}</button>
          <button class="btn" :aria-pressed="mode === 'port'" :class="mode === 'port' && 'btn-primary'" :disabled="busy" @click="mode = 'port'"><FolderOpen :size="16" />{{ strings.port }}</button>
        </div>
        <label class="flex min-w-0 flex-col gap-2"><span class="font-semibold">{{ strings.task }}</span><textarea v-model="task" class="input min-h-32" maxlength="4000" :placeholder="strings.example" :disabled="busy" /><span class="text-[12px] text-muted">{{ strings.taskHint }}</span></label>
        <div class="grid gap-3 sm:grid-cols-2">
          <template v-if="mode === 'new'">
            <label class="flex min-w-0 flex-col gap-1"><span class="label">{{ language === 'ru' ? 'Название мода' : 'Mod name' }}</span><input v-model="modName" class="input" maxlength="80" :placeholder="modId || 'Lantern Tools'" :disabled="busy" /></label>
            <label class="flex min-w-0 flex-col gap-1"><span class="label">{{ language === 'ru' ? 'ID мода' : 'Mod ID' }}</span><input v-model="modId" class="input font-mono" maxlength="64" :placeholder="language === 'ru' ? 'Автоматически' : 'Automatic'" :aria-invalid="invalidId" :disabled="busy" /><span v-if="invalidId" class="text-[12px] text-warn">{{ strings.idHint }}</span></label>
          </template>
          <label v-if="mode === 'port' && !external" class="flex min-w-0 flex-col gap-1"><span class="label">{{ strings.origin }}</span><SelectMenu :model-value="sourceInstance" :options="instanceOptions" :disabled="busy" :aria-label="strings.origin" @update:model-value="changeInstance" /></label>
          <label v-if="mode === 'port' && sourceInstance && !external" class="flex min-w-0 flex-col gap-1"><span class="label">{{ strings.choose }}</span><SelectMenu v-model="sourceFile" :options="fileOptions" searchable :disabled="busy" :placeholder="strings.choose" :aria-label="strings.choose" /></label>
          <div v-if="mode === 'port' && external" class="min-w-0"><p class="label">{{ strings.origin }}</p><p class="break-all font-mono">{{ sourceFile }}</p></div>
        </div>
        <p v-if="!api.isTauri" class="text-muted">{{ strings.desktopOnly }}</p>
        <div class="flex flex-wrap gap-2"><button class="btn btn-primary" :disabled="busy || !canStart" @click="project ? confirm = 'replace' : start()">{{ mode === 'new' ? strings.begin : strings.open }}</button>
          <button v-if="blockedLoader" class="btn" :disabled="busy" @click="standalone">{{ strings.new }}</button>
          <button v-if="project" class="btn" :disabled="busy" @click="editingTarget = false">{{ strings.cancel }}</button>
        </div>
      </div>
      <aside class="card flex min-w-0 flex-col gap-4 p-4 sm:p-5" :aria-label="strings.target">
        <div><p class="label">{{ strings.destination }}</p><p class="mt-1 font-semibold">{{ blockedLoader || 'Fabric' }} <span class="text-muted">· Minecraft</span></p></div>
        <label class="flex min-w-0 flex-col gap-1"><span class="label">{{ strings.target }}</span><SelectMenu v-model="target" :options="targets" searchable :aria-label="strings.target" :disabled="busy" /></label>
        <p v-if="blockedLoader" class="text-sm text-warn">{{ strings.unsupported }}</p>
        <details class="border-t border-line pt-3 text-sm"><summary class="cursor-pointer font-medium">{{ strings.capabilities }}</summary><p class="mt-2 text-muted">{{ strings.scope }}</p></details>
      </aside>
    </div>
    <template v-else-if="project">
      <div class="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-line bg-raised px-4 py-3">
        <div class="flex min-w-0 items-center gap-3"><FileCode2 :size="21" class="shrink-0 text-accent" /><div class="min-w-0"><h3 class="break-words font-semibold">{{ project.name }}</h3><p class="text-[12px] text-muted">Fabric · Minecraft {{ project.minecraft }}</p></div></div>
        <div class="flex gap-2"><button class="btn" :disabled="busy" @click="standalone">{{ strings.openAnother }}</button><button class="btn btn-ghost" :disabled="busy" @click="confirm = 'clear'">{{ strings.close }}</button></div>
      </div>
      <details class="card p-3"><summary class="cursor-pointer font-medium">{{ strings.context }} · {{ project.files.length }}</summary>
        <details v-for="f in project.files" :key="f.path" class="mt-2"><summary class="selectable cursor-pointer break-all font-mono text-[12px]">{{ f.path }}</summary><pre class="selectable mt-1 max-h-64 overflow-auto rounded bg-base p-3">{{ f.content }}</pre></details>
        <p class="my-2 text-muted">{{ strings.attachHint }}</p><button class="btn" :disabled="busy" @click="project.files.length ? confirm = 'sources' : sources()">{{ strings.attach }}</button>
      </details>
      <div v-if="!project.files.length && !project.proposal.length" class="rounded-lg border border-warn/40 p-4"><p class="mb-2">{{ strings.noSources }}</p><div class="flex flex-wrap gap-2"><button class="btn btn-primary" :disabled="busy" @click="recover">{{ strings.recover }}</button><button class="btn" :disabled="busy" @click="sources">{{ strings.attach }}</button></div><p class="mt-2 text-[12px] text-muted">{{ strings.recoverHint }}</p></div>
      <div v-else class="flex flex-col gap-3">
        <div v-if="project.messages.length" class="flex flex-col gap-3" role="log" :aria-label="strings.history">
          <article v-for="(m, index) in project.messages" :key="index" class="min-w-0 rounded-lg border border-line px-4 py-3" :class="m.role === 'user' ? 'ms-5 bg-raised' : 'me-5 bg-base'">
            <p class="label">{{ m.role === 'user' ? strings.user : strings.assistant }}</p><AiAnswer v-if="m.role === 'assistant'" :source="m.content" /><p v-else class="selectable whitespace-pre-wrap break-words">{{ m.content }}</p>
          </article>
        </div>
        <div v-if="project.proposal.length" class="card flex flex-col gap-2 border-accent/50 p-4">
          <h3 class="flex items-center gap-2 font-semibold"><Code2 :size="16" />{{ strings.review }} · {{ project.proposal.length }}</h3>
          <details v-for="f in project.proposal" :key="f.path"><summary class="selectable cursor-pointer break-all font-mono">{{ f.path }}</summary>
            <div class="grid min-w-0 gap-2 sm:grid-cols-2"><div class="min-w-0"><p class="label">{{ strings.before }}</p><pre class="selectable max-h-64 overflow-auto rounded bg-base p-2">{{ project.files.find(old => old.path === f.path)?.content ?? strings.added }}</pre></div><div class="min-w-0"><p class="label">{{ strings.after }}</p><pre class="selectable max-h-64 overflow-auto rounded bg-base p-2">{{ f.content }}</pre></div></div>
          </details>
          <div class="flex flex-wrap gap-2"><button class="btn btn-primary" :disabled="busy" @click="review(true)">{{ strings.accept }}</button><button class="btn" :disabled="busy" @click="review(false)">{{ strings.discard }}</button></div>
        </div>
        <div v-if="project.diagnostics" role="alert"><p class="font-semibold text-warn">{{ strings.diagnostics }}</p><pre class="selectable max-h-48 overflow-auto whitespace-pre-wrap rounded bg-base p-3">{{ project.diagnostics }}</pre><button v-if="!project.proposal.length && !message.trim()" class="btn mt-2" :disabled="busy" @click="prepareRepair">{{ language === 'ru' ? 'Подготовить запрос на исправление' : 'Prepare a repair request' }}</button></div>
        <form v-if="!project.proposal.length" ref="logEnd" class="card flex flex-col gap-2 p-3" @submit.prevent="ask">
          <label class="flex flex-col gap-2"><span class="flex items-center gap-2 font-medium"><MessageSquare :size="15" />{{ strings.prompt }}</span><textarea v-model="message" class="input min-h-20" maxlength="4000" :placeholder="strings.example" :disabled="busy" @keydown.ctrl.enter.prevent="ask" @keydown.meta.enter.prevent="ask" /></label>
          <label v-if="project.diagnostics" class="flex items-center gap-2"><input v-model="diagnostics" type="checkbox" />{{ strings.include }}</label>
          <div class="flex flex-wrap items-end justify-between gap-2"><div class="min-w-0 flex-1 text-[12px] text-muted"><p>{{ strings.share }}</p><p v-if="ai?.configured" class="mt-1 break-all font-mono">{{ ai.model }} · {{ ai.destination }}</p></div>
            <button v-if="ai?.configured" class="btn btn-primary" type="submit" :disabled="busy || !message.trim()"><ArrowUp :size="15" />{{ strings.send }}</button><button v-else type="button" class="btn btn-primary" :disabled="busy" @click="emit('configure')">{{ t.ai.configure }}</button>
          </div>
        </form>
        <div v-if="!project.proposal.length" class="flex flex-wrap items-center gap-2 border-t border-line pt-3"><button v-if="!project.built" class="btn" :disabled="busy" @click="build"><Hammer :size="15" />{{ strings.build }}</button><button v-else class="btn btn-primary" :disabled="busy" @click="saveJar"><Save :size="15" />{{ strings.export }}</button><p class="min-w-40 flex-1 text-[12px] text-muted">{{ project.built ? strings.built : strings.buildHint }}</p></div>
        <div v-if="project.built && !project.proposal.length && installChoices.length" class="flex flex-wrap items-end gap-2">
          <label class="flex min-w-44 flex-col gap-1"><span class="label">{{ strings.installTo }}</span><SelectMenu v-model="installTarget" :options="installChoices" :aria-label="strings.installTo" :disabled="busy" /></label>
          <button class="btn" :disabled="busy || !matchingInstall" @click="confirm = 'install'">{{ strings.install }}</button>
        </div>
      </div>
    </template>
    <p v-if="busy" role="status" class="text-muted">{{ strings.loading }}</p><p v-if="error" role="alert" class="selectable break-words text-danger">{{ error }}</p><p v-if="notice" role="status" class="text-ok">{{ notice }}</p>
    <ConfirmDialog v-if="confirm === 'install'" :title="`${strings.installTo}: ${matchingInstall?.label}`" :text="strings.installHint" :confirm-label="strings.install" @close="confirm = null" @confirm="install" />
    <ConfirmDialog v-else-if="confirm" :title="confirm === 'sources' ? strings.attach : confirm === 'clear' ? strings.close : strings.replace" :text="confirm === 'sources' ? strings.attachHint : strings.replaceHint" :confirm-label="confirm === 'sources' ? strings.attach : confirm === 'clear' ? strings.close : strings.replaceAction" @close="confirm = null" @confirm="confirm === 'sources' ? sources() : confirm === 'clear' ? clear() : start()" />
  </section>
</template>
