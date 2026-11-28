<script setup lang="ts">
import { ArrowUp, ChevronDown, Code2, FileCode2, FolderOpen, Hammer, MessageSquare, Save } from '@lucide/vue'
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import * as api from '../api/commands'
import { javaWorkshop as desk, type JavaDraft, type JavaInput } from '../api/javaWorkshop'
import type { AiSettings, LoaderId, LoaderVersion, LocalResource, MinecraftVersion } from '../api/types'
import { language, t } from '../i18n'
import { javaWorkshopText } from '../i18n/javaWorkshop'
import { useInstancesStore } from '../stores/instances'
import { useLayoutStore } from '../stores/layout'
import { errorMessage, LOADER_LABELS, loaderOf, minecraftVersionOf } from '../utils/format'
import { useRatscanStore } from '../stores/ratscan'
import { workshopRequest, type WorkshopRequest } from '../utils/modWorkshop'
import AiAnswer from './AiAnswer.vue'
import ConfirmDialog from './ConfirmDialog.vue'
import SelectMenu from './SelectMenu.vue'

const props = defineProps<{ active: boolean }>()
const emit = defineEmits<{ configure: [] }>()
const strings = computed(() => javaWorkshopText[language.value])
const instances = useInstancesStore()
const project = ref<JavaDraft | null>(null)
const ai = ref<AiSettings>()
const target = ref('')
const loader = ref<LoaderId | null>(null)
const loaderVersion = ref('')
const loaderVersions = ref<LoaderVersion[]>([])
const loadingLoaders = ref(false)
const loaderError = ref('')
const loaderOptions = (Object.keys(LOADER_LABELS) as LoaderId[]).map(value => ({ value, label: LOADER_LABELS[value] }))
const loaderVersionOptions = computed(() => loaderVersions.value.map(v => ({ value: v.version, label: v.version })))
const targetMismatch = computed(() => !!project.value && (project.value.minecraft !== target.value || project.value.loader !== loader.value || project.value.loaderVersion !== loaderVersion.value))
let loaderRequest = 0
const loaderRetry = ref(0)
watch([target, loader, loaderRetry], async ([mc, selected]) => {
  const request = ++loaderRequest
  const handoff = workshopRequest.value
  const saved = handoff?.minecraftVersion === mc && handoff.loader === selected ? handoff.loaderVersion
    : project.value?.minecraft === mc && project.value.loader === selected ? project.value.loaderVersion : undefined
  const wanted = saved || loaderVersion.value
  loaderVersions.value = []; loaderVersion.value = ''; loaderError.value = ''
  if (!mc || !selected) { loadingLoaders.value = false; return }
  loadingLoaders.value = true
  try {
    const versions = await api.listLoaderVersions(mc, selected)
    if (request !== loaderRequest) return
    loaderVersions.value = versions
    // Do not silently attach or retarget a saved project using a different loader release.
    loaderVersion.value = versions.find(v => v.version === wanted)?.version ?? (saved ? '' : (versions.find(v => v.recommended) ?? versions[0])?.version ?? '')
  } catch (cause) { if (request === loaderRequest) loaderError.value = errorMessage(cause) }
  finally { if (request === loaderRequest) loadingLoaders.value = false }
})
const installTarget = ref('')
const installChoices = computed(() => instances.instances.filter(i => project.value && minecraftVersionOf(i) === project.value.minecraft && loaderOf(i)?.id === project.value.loader && loaderOf(i)?.version === project.value.loaderVersion && !loaderOf(i)?.disabled && instances.stateOf(i.id) === 'stopped').map(i => ({ value: i.id, label: i.name })))
const sourceInstance = ref('')
const sourceFile = ref('')
const external = ref(false)
const mods = ref<LocalResource[]>([])
const versions = ref<MinecraftVersion[]>([])
const busy = ref(false)
const message = ref('')
const diagnostics = ref(false)
const error = ref('')
const notice = ref('')
const confirm = ref<'replace' | 'clear' | 'sources' | 'install' | null>(null)
const matchingInstall = computed(() => installChoices.value.find(i => i.value === installTarget.value))
const logEnd = ref<HTMLElement>()
const attachmentsOpen = ref(false)
const initialized = ref(false)
let handledRequest: WorkshopRequest | null = null
const targets = computed(() => [...new Set([target.value, ...versions.value.filter(v => v.type === 'release').map(v => v.version)].filter(Boolean))].map(value => ({ value, label: value })))
const instanceOptions = computed(() => instances.instances.map(i => ({ value: i.id, label: i.name })))
const fileOptions = computed(() => [...new Set([sourceFile.value, ...mods.value.map(mod => mod.fileName)].filter(Boolean))].map(value => ({ value, label: value })))
const canStart = computed(() => api.isTauri && !!target.value && !!loader.value && !loadingLoaders.value && !loaderError.value && loaderVersions.value.some(v => v.version === loaderVersion.value))
const pendingInput = ref<JavaInput | null>(null)
const allowNetwork = ref(false)
const progress = ref('')
const fileFilter = ref('')
const selectedPath = ref('')
const filteredFiles = computed(() => project.value?.files.filter(f => f.path.toLowerCase().includes(fileFilter.value.toLowerCase())) ?? [])
const selectedFile = computed(() => project.value?.files.find(f => f.path === selectedPath.value))
const hasProposal = computed(() => !!project.value && (project.value.proposal.length > 0 || project.value.deletes.length > 0))
let progressTimer: ReturnType<typeof setInterval> | undefined
watch(busy, value => {
  if (progressTimer) clearInterval(progressTimer)
  progressTimer = undefined
  progress.value = ''
  if (value && api.isTauri) progressTimer = setInterval(() => { void desk.progress().then(value => { if (busy.value) progress.value = value ?? '' }).catch(cause => { error.value = errorMessage(cause) }) }, 1000)
})
onUnmounted(() => { if (progressTimer) clearInterval(progressTimer) })

watch(() => props.active, visible => { if (!visible) cancelPrompt() })
watch(() => props.active, async visible => {
  if (!visible) return
  try { ai.value = await api.getAiSettings() } catch (cause) { ai.value = undefined; error.value = errorMessage(cause) }
})
watch(workshopRequest, request => {
  if (!request) return
  installTarget.value = request.targetInstanceId ?? request.instanceId
  sourceInstance.value = request.instanceId
  sourceFile.value = request.fileName ?? ''
  external.value = !!request.path
  target.value = request.minecraftVersion
  loader.value = request.loader
  loaderVersion.value = request.loaderVersion
}, { immediate: true })
watch(sourceInstance, async (id, _previous, onCleanup) => {
  mods.value = []
  if (!id || !api.isTauri) return
  let active = true
  onCleanup(() => { active = false })
  try { const found = await api.listLocalResources(id, 'mod'); if (active) mods.value = found }
  catch (cause) { if (active) error.value = errorMessage(cause) }
}, { immediate: true })
function chooseTarget(mc: string, family: LoaderId | null, version: string) {
  if (!version && mc === target.value && family === loader.value) return
  target.value = mc; loader.value = family; loaderVersion.value = version
  // An explicit selection may replace an unavailable migration target; fetching a list may not.
  if (workshopRequest.value) workshopRequest.value = { ...workshopRequest.value, minecraftVersion: mc, loader: family, loaderVersion: version }
}
function changeInstance(id: string) { sourceInstance.value = id; sourceFile.value = ''; external.value = false }
function standalone() { workshopRequest.value = null; sourceInstance.value = ''; sourceFile.value = ''; external.value = false; if (project.value) { target.value = project.value.minecraft; loader.value = project.value.loader; loaderVersion.value = project.value.loaderVersion } }
function cancelPrompt() {
  if (confirm.value === 'replace') { pendingInput.value = null; standalone() }
  confirm.value = null
}
// Choosing «Перенести с нейросетью» already selected this exact mod. Attach it locally without
// asking the same question twice, but never replace a live draft or send to a model implicitly.
watch([workshopRequest, initialized, () => props.active, busy, canStart], ([request, loaded, visible, working]) => {
  if (!request || !loaded || !visible || working || request === handledRequest || !canStart.value || !request.fileName) return
  if (request.minecraftVersion !== target.value || request.loader !== loader.value || (request.loaderVersion && request.loaderVersion !== loaderVersion.value)) return
  handledRequest = request
  attach(request.path ? { kind: 'pickJar', expectedName: request.fileName, grantedPath: request.path } : { kind: 'installed', instanceId: request.instanceId, fileName: request.fileName })
}, { flush: 'post' })
async function run(action: () => Promise<void>) {
  if (busy.value) return
  busy.value = true; error.value = ''; notice.value = ''
  try { await action() } catch (cause) { error.value = errorMessage(cause) } finally { busy.value = false }
}
onMounted(() => run(async () => {
  if (api.isTauri) project.value = await desk.status()
  initialized.value = true
  const [settings, available] = await Promise.all([api.getAiSettings(), api.listMinecraftVersions()])
  ai.value = settings; versions.value = available
  if (!workshopRequest.value) {
    const selected = instances.byId(useLayoutStore().selectedId ?? '')
    const current = selected && loaderOf(selected)
    loader.value = project.value?.loader ?? (current && !current.disabled ? current.id : 'fabric')
    loaderVersion.value = project.value?.loaderVersion ?? (current && !current.disabled ? current.version : '')
    target.value = project.value?.minecraft ?? (selected ? minecraftVersionOf(selected) : '')
  }
  if (!target.value) target.value = (available.find(v => v.recommended) ?? available.find(v => v.type === 'release'))?.version ?? ''
}))
function attach(input: JavaInput) {
  if (!canStart.value) return
  pendingInput.value = input
  if (project.value) confirm.value = 'replace'
  else void startAttachment()
}
async function startAttachment() {
  const input = pendingInput.value
  confirm.value = null
  if (!input) return
  await run(async () => {
    try {
      const result = await desk.start(project.value?.revision ?? null, target.value, input, loader.value!, loaderVersion.value)
      if (!result) { standalone(); return }
      project.value = result; diagnostics.value = false; workshopRequest.value = null
      selectedPath.value = ''; fileFilter.value = ''; allowNetwork.value = false
      if (!message.value.trim() && result.imported) message.value = language.value === 'ru'
        ? `Перенеси ${result.name} на Minecraft ${result.minecraft}, сохранив его поведение.`
        : `Port ${result.name} to Minecraft ${result.minecraft} while preserving its behavior.`
      attachmentsOpen.value = false
    } finally { pendingInput.value = null }
  })
}
function sources() {
  confirm.value = null
  void run(async () => { const next = await desk.sources(project.value!.revision); if (next) project.value = next })
}
function ask() {
  const cfg = ai.value, prompt = message.value.trim()
  if (!cfg?.configured || !prompt || !canStart.value || workshopRequest.value || pendingInput.value || targetMismatch.value || hasProposal.value) return
  void run(async () => {
    let current = project.value
    if (!current) {
      const id = `mod_${crypto.randomUUID().slice(0, 8)}`
      current = await desk.start(null, target.value, { kind: 'new', id, name: id }, loader.value!, loaderVersion.value)
      if (!current) return
      project.value = current
    }
    if (current.needsSources) return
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
  if (!id || targetMismatch.value) return
  void run(async () => {
    const file = await desk.install(project.value!.revision, id)
    useRatscanStore().scanAdded(id, [file]); notice.value = `${t.instance.installedVersion}: ${file}`
  })
}
function applyTarget() {
  if (!project.value || !loader.value || !canStart.value || hasProposal.value || !targetMismatch.value) return
  void run(async () => { project.value = await desk.retarget(project.value!.revision, target.value, loader.value!, loaderVersion.value); allowNetwork.value = false })
}
function build() { if (targetMismatch.value) return; void run(async () => { const network = allowNetwork.value; allowNetwork.value = false; project.value = await desk.build(project.value!.revision, network) }) }
function verify() { const cfg = ai.value; if (!cfg?.configured || targetMismatch.value) return; void run(async () => { const network = allowNetwork.value; allowNetwork.value = false; project.value = await desk.verify(project.value!.revision, cfg.destination, cfg.model, network) }) }
function addLibrary(modDependency: boolean) { void run(async () => { const next = await desk.addLibrary(project.value!.revision, modDependency); if (next) project.value = next }) }
function exportProject() { void run(async () => { if (await desk.exportProject(project.value!.revision)) notice.value = strings.value.savedProject }) }
function cancelOperation() { void desk.cancel().catch(cause => { error.value = errorMessage(cause) }) }
function saveJar() { void run(async () => { if (await desk.export(project.value!.revision)) notice.value = strings.value.saved }) }
function clear() { confirm.value = null; void run(async () => { await desk.clear(project.value!.revision); project.value = null; message.value = ''; diagnostics.value = false; allowNetwork.value = false; selectedPath.value = ''; fileFilter.value = ''; standalone() }) }
</script>

<template>
  <section class="flex min-w-0 flex-col gap-4" :aria-label="strings.title">
    <div class="flex flex-wrap items-end gap-3 border-b border-line pb-4">
      <label class="flex min-w-44 flex-col gap-1"><span class="label">{{ strings.target }}</span><SelectMenu :model-value="target" :options="targets" searchable :aria-label="strings.target" :disabled="busy || hasProposal" @update:model-value="chooseTarget($event, loader, '')" /></label>
      <label class="flex min-w-44 flex-col gap-1"><span class="label">{{ strings.loader }}</span><SelectMenu :model-value="loader ?? ''" :options="loaderOptions" :placeholder="strings.chooseLoader" :aria-label="strings.loader" :disabled="busy || hasProposal" @update:model-value="chooseTarget(target, $event as LoaderId, '')" /></label>
      <label class="flex min-w-44 flex-col gap-1"><span class="label">{{ strings.loaderVersion }}</span><SelectMenu :model-value="loaderVersion" :options="loaderVersionOptions" searchable :placeholder="strings.loaderVersion" :aria-label="strings.loaderVersion" :disabled="busy || hasProposal || loadingLoaders || !loaderVersions.length" @update:model-value="chooseTarget(target, loader, $event)" /></label>
      <button type="button" class="btn" :aria-expanded="attachmentsOpen" aria-controls="workshop-attachments" @click="attachmentsOpen = !attachmentsOpen"><FolderOpen :size="15" aria-hidden="true" />{{ strings.attachMenu }}<ChevronDown :size="14" aria-hidden="true" /></button>
      <button v-if="targetMismatch" class="btn btn-primary" type="button" :disabled="busy || hasProposal || !canStart" @click="applyTarget">{{ strings.applyTarget }}</button>
      <button v-if="workshopRequest" class="btn btn-ghost" type="button" :disabled="busy" @click="standalone">{{ strings.cancelSource }}</button>
      <p v-if="loadingLoaders" class="w-full text-sm text-muted">{{ strings.loading }}</p>
      <div v-else-if="loaderError" role="alert" class="w-full text-sm text-danger">{{ loaderError }} <button class="btn" type="button" @click="loaderRetry++">{{ t.gallery.retry }}</button></div>
      <p v-else-if="target && loader && !loaderVersions.length" class="w-full text-sm text-warn">{{ strings.noLoaderVersions }}</p>
      <p v-else-if="loader && loaderVersions.length && !loaderVersion" class="w-full text-sm text-warn">{{ strings.chooseLoaderVersion }}</p>
      <p v-else-if="targetMismatch" class="w-full text-sm text-warn">{{ strings.targetMismatch }}</p>
    </div>
    <div v-show="attachmentsOpen" id="workshop-attachments" class="card flex flex-wrap items-end gap-2 p-3">
        <button class="btn" :disabled="busy || !canStart" @click="attach({ kind: 'pickJar' })">{{ strings.attachJar }}</button>
        <button class="btn" :disabled="busy || !canStart" @click="attach({ kind: 'pickProject' })">{{ strings.projectFolder }}</button>
        <button v-if="project" class="btn" :disabled="busy" @click="addLibrary(false)">{{ strings.library }}</button>
        <button v-if="project" class="btn" :disabled="busy" @click="addLibrary(true)">{{ strings.modLibrary }}</button>
        <label class="flex min-w-44 flex-col gap-1"><span class="label">{{ strings.instance }}</span><SelectMenu :model-value="sourceInstance" :options="instanceOptions" :disabled="busy" :aria-label="strings.instance" :placeholder="strings.instance" @update:model-value="changeInstance" /></label>
        <label v-if="sourceInstance && !external" class="flex min-w-44 flex-col gap-1"><span class="label">{{ strings.choose }}</span><SelectMenu :model-value="sourceFile" :options="fileOptions" searchable :disabled="busy || !canStart" :placeholder="strings.choose" :aria-label="strings.choose" @update:model-value="sourceFile = $event; attach({ kind: 'installed', instanceId: sourceInstance, fileName: $event })" /></label>
    </div>
    <p v-if="!api.isTauri" class="text-muted">{{ strings.desktopOnly }}</p>
    <template v-if="project">
      <div class="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-line bg-raised px-4 py-3">
        <div class="flex min-w-0 items-center gap-3"><FileCode2 :size="21" class="shrink-0 text-accent" /><div class="min-w-0"><h3 class="break-words font-semibold">{{ project.fileName || project.name }}</h3><p class="text-[12px] text-muted">{{ LOADER_LABELS[project.loader] }} {{ project.loaderVersion }} · Minecraft {{ project.environment?.minecraft || project.minecraft }}</p></div></div>
        <div class="flex gap-2"><button class="btn btn-ghost" :disabled="busy" @click="confirm = 'clear'">{{ strings.close }}</button></div>
      </div>
      <details class="card p-3"><summary class="btn w-fit cursor-pointer"><FileCode2 :size="15" aria-hidden="true" />{{ strings.context }} · {{ project.files.length }}<ChevronDown :size="14" aria-hidden="true" /></summary>
        <input v-model="fileFilter" class="input mt-2 w-full" :placeholder="strings.searchFiles" :aria-label="strings.searchFiles" />
        <div class="mt-2 max-h-48 overflow-auto"><button v-for="f in filteredFiles" :key="f.path" class="tool w-full justify-start break-all text-left font-mono text-[12px]" :class="selectedPath === f.path && 'tool-active'" :aria-pressed="selectedPath === f.path" @click="selectedPath = f.path">{{ f.path }}</button></div>
        <pre v-if="selectedFile" class="selectable mt-1 max-h-64 overflow-auto rounded bg-base p-3">{{ selectedFile.content }}</pre>
        <p v-for="dependency in project.dependencies" :key="dependency" class="break-all text-sm text-muted">{{ dependency }}</p>
        <p class="my-2 text-muted">{{ strings.attachHint }}</p><button class="btn" :disabled="busy" @click="project.files.length ? confirm = 'sources' : sources()">{{ strings.attach }}</button>
      </details>
      <div v-if="project.needsSources && !hasProposal" class="rounded-lg border border-warn/40 p-4"><p class="mb-2">{{ strings.noSources }}</p><div class="flex flex-wrap gap-2"><button class="btn btn-primary" :disabled="busy" @click="recover">{{ strings.recover }}</button><button class="btn" :disabled="busy" @click="sources">{{ strings.attach }}</button></div><p class="mt-2 text-[12px] text-muted">{{ strings.recoverHint }}</p></div>
      <div v-else class="flex flex-col gap-3">
        <div v-if="project.messages.length" class="flex flex-col gap-3" role="log" :aria-label="strings.history">
          <article v-for="(m, index) in project.messages" :key="index" class="min-w-0 rounded-lg border border-line px-4 py-3" :class="m.role === 'user' ? 'ms-5 bg-raised' : 'me-5 bg-base'">
            <p class="label">{{ m.role === 'user' ? strings.user : strings.assistant }}</p><AiAnswer v-if="m.role === 'assistant'" :source="m.content" /><p v-else class="selectable whitespace-pre-wrap break-words">{{ m.content }}</p>
          </article>
        </div>
        <div v-if="hasProposal" class="card flex flex-col gap-2 border-accent/50 p-4">
          <h3 class="flex items-center gap-2 font-semibold"><Code2 :size="16" />{{ strings.review }} · {{ project.proposal.length + project.deletes.length }}</h3>
          <details v-for="f in project.proposal" :key="f.path"><summary class="selectable cursor-pointer break-all font-mono">{{ f.path }}</summary>
            <div class="grid min-w-0 gap-2 sm:grid-cols-2"><div class="min-w-0"><p class="label">{{ strings.before }}</p><pre class="selectable max-h-64 overflow-auto rounded bg-base p-2">{{ project.files.find(old => old.path === f.path)?.content ?? strings.added }}</pre></div><div class="min-w-0"><p class="label">{{ strings.after }}</p><pre class="selectable max-h-64 overflow-auto rounded bg-base p-2">{{ f.content }}</pre></div></div>
          </details>
          <p v-if="project.checkedProposal" role="status" class="text-ok">{{ strings.candidateBuilt }}</p>
          <p v-for="path in project.deletes" :key="path" class="break-all font-mono text-sm">{{ strings.deleted }}: {{ path }}</p>
          <div class="flex flex-wrap gap-2"><button class="btn btn-primary" :disabled="busy" @click="review(true)">{{ strings.accept }}</button><button class="btn" :disabled="busy" @click="review(false)">{{ strings.discard }}</button></div>
        </div>
        <div v-if="project.diagnostics" role="alert"><p class="font-semibold text-warn">{{ strings.diagnostics }}</p><pre class="selectable max-h-48 overflow-auto whitespace-pre-wrap rounded bg-base p-3">{{ project.diagnostics }}</pre><button v-if="!hasProposal && !message.trim()" class="btn mt-2" :disabled="busy" @click="prepareRepair">{{ language === 'ru' ? 'Подготовить запрос на исправление' : 'Prepare a repair request' }}</button></div>
        <details class="border-t border-line pt-3"><summary class="btn w-fit cursor-pointer"><Hammer :size="15" aria-hidden="true" />{{ strings.buildSection }}<ChevronDown :size="14" aria-hidden="true" /></summary>
          <div class="mt-2 flex flex-wrap items-center gap-2">
            <label class="w-full text-sm"><input v-model="allowNetwork" type="checkbox" :disabled="busy" /> {{ strings.network }}</label>
            <button v-if="!hasProposal" class="btn" :disabled="busy || targetMismatch" @click="build"><Hammer :size="15" />{{ strings.build }}</button>
            <button class="btn" :disabled="busy || targetMismatch || !ai?.configured" @click="verify">{{ strings.verify }}</button>
            <button v-if="project.built && !hasProposal" class="btn" :disabled="busy || targetMismatch" @click="saveJar"><Save :size="15" />{{ strings.export }}</button>
            <p v-if="ai?.configured" class="w-full break-all text-[12px] text-muted">{{ strings.verifyHint }} {{ ai.model }} · {{ ai.destination }}</p>
          </div>
        </details>
        <div v-if="project.built && !hasProposal && installChoices.length" class="flex flex-wrap items-end gap-2">
          <label class="flex min-w-44 flex-col gap-1"><span class="label">{{ strings.installTo }}</span><SelectMenu v-model="installTarget" :options="installChoices" :aria-label="strings.installTo" :disabled="busy" /></label>
          <button class="btn" :disabled="busy || targetMismatch || !matchingInstall" @click="confirm = 'install'">{{ strings.install }}</button>
        </div>
      </div>
      <button class="btn btn-ghost self-start" :disabled="busy || hasProposal || targetMismatch || project.needsSources" @click="exportProject">{{ strings.exportProject }}</button>
    </template>
    <form v-if="!hasProposal" ref="logEnd" class="card flex min-w-0 flex-col gap-3 p-4" @submit.prevent="ask">
      <label class="flex flex-col gap-2"><span class="flex items-center gap-2 font-medium"><MessageSquare :size="15" />{{ strings.prompt }}</span><textarea v-model="message" class="input min-h-32" maxlength="4000" :placeholder="strings.example" :disabled="busy" @keydown.ctrl.enter.prevent="ask" @keydown.meta.enter.prevent="ask" /></label>
      <label v-if="project?.diagnostics" class="flex items-center gap-2"><input v-model="diagnostics" type="checkbox" />{{ strings.include }}</label>
      <div class="flex flex-wrap items-end justify-between gap-2"><div class="min-w-0 flex-1 text-[12px] text-muted"><p>{{ strings.share }}</p><p v-if="ai?.configured" class="mt-1 break-all font-mono">{{ ai.model }} · {{ ai.destination }}</p></div>
        <button v-if="ai?.configured" class="btn btn-primary" type="submit" :disabled="busy || !message.trim() || !canStart || !!workshopRequest || !!pendingInput || (!!project && (project.needsSources || targetMismatch))"><ArrowUp :size="15" />{{ strings.send }}</button><button v-else type="button" class="btn btn-primary" :disabled="busy" @click="emit('configure')">{{ strings.configureModel }}</button>
      </div>
    </form>
    <div v-if="busy" role="status" class="flex items-center gap-2 text-muted"><span>{{ progress || strings.loading }}</span><button class="btn btn-ghost" @click="cancelOperation">{{ strings.stop }}</button></div><p v-if="error" role="alert" class="selectable break-words text-danger">{{ error }}</p><p v-if="notice" role="status" class="text-ok">{{ notice }}</p>
    <ConfirmDialog v-if="confirm === 'install'" :title="`${strings.installTo}: ${matchingInstall?.label}`" :text="strings.installHint" :confirm-label="strings.install" @close="confirm = null" @confirm="install" />
    <ConfirmDialog v-else-if="confirm" :title="confirm === 'sources' ? strings.attach : confirm === 'clear' ? strings.close : strings.replace" :text="confirm === 'sources' ? strings.attachHint : strings.replaceHint" :confirm-label="confirm === 'sources' ? strings.attach : confirm === 'clear' ? strings.close : strings.replaceAction" @close="cancelPrompt" @confirm="confirm === 'sources' ? sources() : confirm === 'clear' ? clear() : startAttachment()" />
  </section>
</template>
