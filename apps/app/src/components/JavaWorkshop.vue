<script setup lang="ts">
import { ChevronDown, Code2, FileCode2, FolderOpen, Hammer, MessagesSquare, Package, Save } from '@lucide/vue'
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import * as api from '../api/commands'
import { javaWorkshop as desk, type JavaDraft, type JavaInput } from '../api/javaWorkshop'
import { prepareCrashChat, type CrashChatPreview, type CrashFileKind } from '../api/crashChat'
import type { SessionData } from '../api/chatSessions'
import { chatText } from '../i18n/chat'
import type { AiSettings, LoaderId, LoaderVersion, LocalResource, MinecraftVersion } from '../api/types'
import { language, t } from '../i18n'
import { javaWorkshopText } from '../i18n/javaWorkshop'
import { useInstancesStore } from '../stores/instances'
import { useLayoutStore } from '../stores/layout'
import { errorMessage, LOADER_LABELS, loaderOf, minecraftVersionOf } from '../utils/format'
import { useRatscanStore } from '../stores/ratscan'
import { workshopRequest as handoff, workshopRequestSession, type WorkshopRequest } from '../utils/modWorkshop'
import { useChatSessionsStore } from '../stores/chatSessions'
import ChatFrame from './ChatFrame.vue'
import ChatFileStrip from './ChatFileStrip.vue'
import ChatFileChoices from './ChatFileChoices.vue'
import ConfirmDialog from './ConfirmDialog.vue'
import SelectMenu from './SelectMenu.vue'

const props = defineProps<{ active: boolean; sessionId: string; initialProject: JavaDraft | null }>()
const emit = defineEmits<{ configure: []; logs: [draft: string, revision: number | null]; busy: [value: boolean]; newSession: []; newProject: [input: JavaInput, target: SessionData['target']]; reopen: [] }>()
const sessions = useChatSessionsStore()
const sessionId = props.sessionId
const workshopRequest = computed({ get: () => workshopRequestSession.value === sessionId ? handoff.value : null, set: value => { if (workshopRequestSession.value === sessionId) handoff.value = value } })
const pendingMessage = ref(''), nextDraft = ref('')
const message = computed({
  get: () => pendingMessage.value ? nextDraft.value : sessions.record(sessionId).data.draft,
  set: draft => { if (pendingMessage.value) nextDraft.value = draft; sessions.patch(sessionId, { draft }) },
})
const strings = computed(() => javaWorkshopText[language.value])
const instances = useInstancesStore()
const project = ref<JavaDraft | null>(props.initialProject)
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
const catalogRequested = ref(false)
watch([target, loader, loaderRetry, catalogRequested], async ([mc, selected, , requested]) => {
  if (!requested) return
  const request = ++loaderRequest
  const handoff = workshopRequest.value
  const saved = handoff?.minecraftVersion === mc && handoff.loader === selected ? handoff.loaderVersion
    : project.value?.minecraft === mc && project.value.loader === selected ? project.value.loaderVersion : undefined
  const wanted = loaderVersion.value || saved
  loaderVersions.value = []; loaderError.value = ''
  if (!mc || !selected) { loadingLoaders.value = false; return }
  loadingLoaders.value = true
  try {
    const versions = await api.listLoaderVersions(mc, selected)
    if (request !== loaderRequest) return
    loaderVersions.value = versions
    // Do not silently attach or retarget a saved project using a different loader release.
    loaderVersion.value = versions.find(v => v.version === wanted)?.version ?? (wanted || (versions.find(v => v.recommended) ?? versions[0])?.version || '')
  } catch (cause) {
    if (request === loaderRequest) {
      loaderError.value = errorMessage(cause)
    }
  } finally { if (request === loaderRequest) loadingLoaders.value = false }
})
const installTarget = ref('')
const installChoices = computed(() => instances.instances.filter(i => project.value && minecraftVersionOf(i) === project.value.minecraft && loaderOf(i)?.id === project.value.loader && loaderOf(i)?.version === project.value.loaderVersion && !loaderOf(i)?.disabled && instances.stateOf(i.id) === 'stopped').map(i => ({ value: i.id, label: i.name })))
const sourceInstance = ref('')
const sourceFile = ref('')
const external = ref(false)
const mods = ref<LocalResource[]>([])
const versions = ref<MinecraftVersion[]>([])
const busy = ref(false)
const diagnostics = ref(false)
const error = ref('')
const notice = ref('')
const confirm = ref<'replace' | 'sources' | 'install' | null>(null)
const matchingInstall = computed(() => installChoices.value.find(i => i.value === installTarget.value))
const chat = ref<InstanceType<typeof ChatFrame>>()
const evidence = ref<CrashChatPreview | null>(null)
const selectedKinds = ref<CrashFileKind[]>([])
const selectedLogs = computed(() => evidence.value?.files.filter(f => selectedKinds.value.includes(f.kind)) ?? [])
const preparingLogs = ref(false)
let evidenceRequest = 0
const chatMessages = computed(() => [...(project.value?.messages ?? []), ...(pendingMessage.value ? [{ role: 'user' as const, content: pendingMessage.value, attachments: selectedLogs.value }] : [])])
function toggleLog(kind: CrashFileKind) {
  selectedKinds.value = selectedKinds.value.includes(kind) ? selectedKinds.value.filter(k => k !== kind) : [...selectedKinds.value, kind]
  if (evidence.value?.source.startsWith('archive:')) sessions.patch(sessionId, { selected: selectedKinds.value })
}
function resetLogs() { evidenceRequest++; evidence.value = null; selectedKinds.value = []; preparingLogs.value = false; sessions.patch(sessionId, { attachmentSource: null, selected: null }) }
async function attachCrash(source: string, forRevision: number) {
  if (busy.value || project.value?.revision !== forRevision) { error.value = strings.value.changedProject; return }
  resetLogs()
  const request = evidenceRequest
  preparingLogs.value = true; error.value = ''; notice.value = ''
  try {
    const result = await prepareCrashChat(source)
    if (request !== evidenceRequest || project.value?.revision !== forRevision) return
    if (result.source !== source) throw new Error(strings.value.changedProject)
    evidence.value = result; selectedKinds.value = result.files.map(f => f.kind)
    sessions.patch(sessionId, { attachmentSource: source.startsWith('archive:') ? source : null, selected: source.startsWith('archive:') ? selectedKinds.value : null })
    if (!result.files.length) notice.value = chatText[language.value].noFiles
    await nextTick(); chat.value?.focus()
  } catch (e) { if (request === evidenceRequest) error.value = errorMessage(e) }
  finally { if (request === evidenceRequest) preparingLogs.value = false }
}
defineExpose({ attachCrash, openInput })
const attachmentsOpen = ref(false)
const targetMenu = ref<HTMLDetailsElement>()
function dismissTarget(e: PointerEvent | KeyboardEvent) {
  const menu = targetMenu.value
  if (!menu?.open) return
  if (e instanceof KeyboardEvent) {
    if (e.key !== 'Escape' || e.defaultPrevented) return
    menu.open = false; menu.querySelector('summary')?.focus()
    return
  }
  const target = e.target as Node
  if (menu.contains(target)) return
  // SelectMenu teleports its list and search input to body; choosing an option is still inside.
  const listId = menu.querySelector('[role="combobox"][aria-expanded="true"]')?.getAttribute('aria-controls')
  if (listId && document.getElementById(listId)?.parentElement?.contains(target)) return
  menu.open = false
}
onMounted(() => { document.addEventListener('pointerdown', dismissTarget); document.addEventListener('keydown', dismissTarget) })
onUnmounted(() => { document.removeEventListener('pointerdown', dismissTarget); document.removeEventListener('keydown', dismissTarget) })
const initialized = ref(false)
const initializing = ref(true)
let handledRequest: WorkshopRequest | null = null
const targets = computed(() => [...new Set([target.value, ...versions.value.filter(v => v.type === 'release').map(v => v.version)].filter(Boolean))].map(value => ({ value, label: value })))
const instanceOptions = computed(() => instances.instances.map(i => ({ value: i.id, label: i.name })))
const fileOptions = computed(() => [...new Set([sourceFile.value, ...mods.value.map(mod => mod.fileName)].filter(Boolean))].map(value => ({ value, label: value })))
const canStart = computed(() => api.isTauri && !!target.value && !!loader.value && !!loaderVersion.value && (!catalogRequested.value || (!loadingLoaders.value && !loaderError.value && loaderVersions.value.some(v => v.version === loaderVersion.value))))
const canPrepare = computed(() => api.isTauri && (!catalogRequested.value || canStart.value))
const catalogError = ref('')
let versionRequest: Promise<void> | undefined
function loadGameVersions() {
  if (!versionRequest && !versions.value.length) {
    versionRequest = api.listMinecraftVersions().then(rows => { versions.value = rows }).finally(() => { versionRequest = undefined })
  }
  return versionRequest
}
function recommendedGame() { return (versions.value.find(v => v.recommended) ?? versions.value.find(v => v.type === 'release'))?.version ?? '' }
async function openTargetCatalog() {
  catalogRequested.value = true; catalogError.value = ''
  try { await loadGameVersions(); if (!target.value) target.value = recommendedGame() }
  catch (cause) { catalogError.value = errorMessage(cause) }
}
watch([target, loader, loaderVersion, loaderVersions], () => {
  if (target.value && loader.value && loaderVersion.value && loaderVersions.value.some(v => v.version === loaderVersion.value))
    sessions.patch(sessionId, { target: { minecraft: target.value, loader: loader.value, loaderVersion: loaderVersion.value } })
})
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
  emit('busy', value)
  if (progressTimer) clearInterval(progressTimer)
  progressTimer = undefined
  progress.value = ''
  if (value && api.isTauri) progressTimer = setInterval(() => { void desk.progress().then(value => { if (busy.value) progress.value = value ?? '' }).catch(cause => { error.value = errorMessage(cause) }) }, 1000)
}, { flush: 'sync' })
onUnmounted(() => { if (progressTimer) clearInterval(progressTimer) })

watch(() => props.active, visible => { if (!visible) { cancelPrompt(); if (targetMenu.value) targetMenu.value.open = false } })
watch(() => props.active, async visible => {
  if (!visible) return
  try { ai.value = await api.getAiSettings() } catch (cause) { ai.value = undefined; error.value = errorMessage(cause) }
})
watch([workshopRequest, () => props.active], ([request, active]) => {
  if (!request || !active) return
  void openTargetCatalog()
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
onMounted(async () => {
  const saved = sessions.record(sessionId).data
  if (!workshopRequest.value || !props.active) {
    const selected = instances.byId(useLayoutStore().selectedId ?? '')
    const current = selected && loaderOf(selected)
    loader.value = project.value?.loader ?? saved.target?.loader ?? (current && !current.disabled ? current.id : 'fabric')
    loaderVersion.value = project.value?.loaderVersion ?? saved.target?.loaderVersion ?? (current && !current.disabled ? current.version : '')
    target.value = project.value?.minecraft ?? saved.target?.minecraft ?? (selected ? minecraftVersionOf(selected) : '')
  }
  initialized.value = true
  const restoreRequest = ++evidenceRequest
  try { ai.value = await api.getAiSettings() } catch (cause) { error.value = errorMessage(cause) }
  if (restoreRequest === evidenceRequest && saved.attachmentSource?.startsWith('archive:')) {
    const source = saved.attachmentSource
    const request = restoreRequest
    const selection = [...(saved.selected ?? [])]
    try {
      const result = await prepareCrashChat(source)
      if (request !== evidenceRequest) { initializing.value = false; return }
      if (result.source !== source) throw new Error(strings.value.changedProject)
      evidence.value = result
      selectedKinds.value = selection.filter(kind => result.files.some(file => file.kind === kind))
    } catch (cause) { if (request === evidenceRequest) error.value = errorMessage(cause) }
  }
  initializing.value = false
})
async function validateTarget() {
  if (catalogRequested.value) {
    if (!canStart.value) throw new Error(loaderError.value || strings.value.chooseLoaderVersion)
    return
  }
  // An explicit Send/Attach may need a default kit. Merely opening a saved session never does.
  if (!target.value) { await loadGameVersions(); target.value = recommendedGame() }
  const mc = target.value, family = loader.value ?? 'fabric'
  if (!mc) throw new Error(strings.value.noLoaderVersions)
  loader.value = family
  if (!loaderVersion.value) {
    const found = await api.listLoaderVersions(mc, family)
    loaderVersion.value = (found.find(v => v.recommended) ?? found[0])?.version ?? ''
    if (!loaderVersion.value) throw new Error(strings.value.noLoaderVersions)
  }
  // The native resolver validates the exact release, including an existing instance's target.
  sessions.patch(sessionId, { target: { minecraft: mc, loader: family, loaderVersion: loaderVersion.value } })
}
function attach(input: JavaInput) {
  if (!canPrepare.value) return
  pendingInput.value = input
  if (project.value) confirm.value = 'replace'
  else void startAttachment()
}
async function openInput(input: JavaInput) { pendingInput.value = input; await startAttachment() }
async function startAttachment() {
  const input = pendingInput.value
  confirm.value = null
  if (!input) return
  if (project.value) {
    pendingInput.value = null
    emit('newProject', input, target.value && loader.value && loaderVersion.value ? { minecraft: target.value, loader: loader.value, loaderVersion: loaderVersion.value } : null)
    return
  }
  await run(async () => {
    try {
      await validateTarget()
      const result = await desk.start(project.value?.revision ?? null, target.value, input, loader.value!, loaderVersion.value, sessionId)
      if (!result) { standalone(); return }
      resetLogs(); project.value = result; diagnostics.value = false; workshopRequest.value = null
      if (result.imported) sessions.patch(sessionId, {}, result.fileName || result.name)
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
  const cfg = ai.value, draft = message.value
  const prompt = draft.trim() || (selectedLogs.value.length ? chatText[language.value].crashQuestion : '')
  if (busy.value || preparingLogs.value || !cfg?.configured || !prompt || (!project.value && !canPrepare.value) || workshopRequest.value || pendingInput.value || targetMismatch.value || hasProposal.value || project.value?.needsSources) return
  const crash = evidence.value && selectedLogs.value.length ? { source: evidence.value.source, files: selectedLogs.value } : undefined
  nextDraft.value = ''; pendingMessage.value = prompt
  void run(async () => {
    let sent = false
    try {
      if (!sessions.record(sessionId).data.draft) sessions.patch(sessionId, { draft: prompt })
      await sessions.flush(sessionId)
      let current = project.value
      if (!current) {
        await validateTarget()
        const id = `mod_${crypto.randomUUID().slice(0, 8)}`
        current = await desk.start(null, target.value, { kind: 'new', id, name: id }, loader.value!, loaderVersion.value, sessionId)
        if (!current) { if (!message.value) message.value = draft; return }
        project.value = current
      }
      project.value = await desk.ask(current.revision, cfg.destination, cfg.model, prompt, diagnostics.value, crash)
      diagnostics.value = false
      sent = true
      sessions.patch(sessionId, { draft: nextDraft.value }, prompt)
      await sessions.flush(sessionId)
    } catch (e) {
      if (!sent && !message.value) message.value = draft || prompt
      throw e
    } finally { pendingMessage.value = '' }
  })
}
function prepareRepair() {
  message.value = language.value === 'ru'
    ? 'Исправь ошибки компилятора из приложенного вывода. Сохрани назначение мода, его класс и пакет.'
    : 'Fix the compiler errors in the attached diagnostics. Preserve the mod’s behavior, class and package.'
  diagnostics.value = true
  void nextTick(() => { chat.value?.focus(); chat.value?.scrollToEnd() })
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
</script>

<template>
  <section class="flex min-h-0 min-w-0 flex-1 flex-col" :aria-label="strings.title">
    <ChatFrame ref="chat" v-model="message" :busy="busy" :cancellable="!initializing" :disabled="preparingLogs || (!project && !canPrepare) || !!workshopRequest || !!pendingInput || hasProposal || !!project?.needsSources || targetMismatch" :allow-empty="!!selectedLogs.length" :configured="!!ai?.configured" :model="ai?.model" :destination="ai?.destination" :placeholder="strings.example" :status="pendingMessage ? chatText[language].pending : progress || strings.loading" :show-empty="!project" :messages="chatMessages" @send="ask" @configure="emit('configure')" @settings="v => ai = v" @stop="cancelOperation" @logs="emit('logs', message, project?.revision ?? null)">
      <template #empty><MessagesSquare :size="30" class="mx-auto mb-3 text-accent" aria-hidden="true" /><h2 class="text-xl font-semibold">{{ project?.fileName || project?.name || strings.greeting }}</h2><p class="mt-1.5 text-sm text-muted">{{ strings.empty }}</p></template>
      <template #top>
        <div v-if="project" class="mx-auto flex w-full max-w-[54rem] min-w-0 items-center gap-2 px-4 py-2 text-sm text-muted sm:px-8"><FileCode2 :size="15" class="shrink-0" /><span class="truncate">{{ project.fileName || project.name }}</span><span class="truncate">· {{ LOADER_LABELS[project.loader] }} {{ project.loaderVersion }} · {{ project.minecraft }}</span></div>
      </template>
      <template #attachments>
        <ChatFileStrip :files="selectedLogs" :model="ai?.model" :destination="ai?.destination" :busy="busy" @remove="toggleLog" />
        <span v-if="project?.imported" class="rounded-full border border-line px-2 py-1 text-xs">{{ project.fileName || project.name }}</span>
        <label v-if="project?.diagnostics" class="text-xs text-muted"><input v-model="diagnostics" type="checkbox" /> {{ strings.include }}</label>
      </template>
      <template #tools="{ close }">
        <ChatFileChoices :files="evidence?.files ?? []" :selected="selectedKinds" :busy="busy" @toggle="kind => { toggleLog(kind); close() }" />
        <button type="button" class="tool w-full" :disabled="busy || !canPrepare" @click="close(); attach({ kind: 'pickJar' })"><Package :size="15" aria-hidden="true" />{{ strings.attachJar }}</button>
        <button type="button" class="tool w-full" :disabled="busy || !canPrepare" @click="close(); attach({ kind: 'pickProject' })"><FolderOpen :size="15" aria-hidden="true" />{{ strings.projectFolder }}</button>
        <button type="button" class="tool w-full" :disabled="busy" @click="close(); attachmentsOpen = !attachmentsOpen"><FileCode2 :size="15" aria-hidden="true" />{{ strings.instance }}</button>
        <button type="button" v-if="project" class="tool w-full" :disabled="busy" @click="close(); addLibrary(false)">{{ strings.library }}</button>
        <button type="button" v-if="project" class="tool w-full" :disabled="busy" @click="close(); addLibrary(true)">{{ strings.modLibrary }}</button>
      </template>
      <template #options>
        <details ref="targetMenu" class="relative min-w-0" @toggle="targetMenu?.open && openTargetCatalog()">
          <summary class="btn max-w-56 cursor-pointer text-xs"><span class="truncate"><template v-if="target && loader">{{ target }} · {{ LOADER_LABELS[loader] }} {{ loaderVersion }}</template><template v-else>{{ strings.target }}</template></span><ChevronDown :size="14" class="shrink-0" /></summary>
          <div class="absolute bottom-full start-0 z-20 mb-2 flex w-64 max-w-[80vw] flex-col gap-2 rounded-lg border border-line bg-raised p-3 shadow-lg">
            <div v-if="loaderError || catalogError" role="alert" class="break-words text-sm text-danger">{{ catalogError || loaderError }} <button type="button" class="btn" @click="loaderRetry++; openTargetCatalog()">{{ t.gallery.retry }}</button></div>
            <label class="flex flex-col gap-1"><span class="label">{{ strings.target }}</span><SelectMenu :model-value="target" :options="targets" searchable :aria-label="strings.target" :disabled="busy || hasProposal" @update:model-value="chooseTarget($event, loader, '')" /></label>
            <label class="flex flex-col gap-1"><span class="label">{{ strings.loader }}</span><SelectMenu :model-value="loader ?? ''" :options="loaderOptions" :placeholder="strings.chooseLoader" :aria-label="strings.loader" :disabled="busy || hasProposal" @update:model-value="chooseTarget(target, $event as LoaderId, '')" /></label>
            <label class="flex flex-col gap-1"><span class="label">{{ strings.loaderVersion }}</span><SelectMenu :model-value="loaderVersion" :options="loaderVersionOptions" searchable :placeholder="strings.loaderVersion" :aria-label="strings.loaderVersion" :disabled="busy || hasProposal || loadingLoaders || !loaderVersions.length" @update:model-value="chooseTarget(target, loader, $event)" /></label>
            <button type="button" v-if="targetMismatch" class="btn btn-primary" :disabled="busy || hasProposal || !canStart" @click="applyTarget">{{ strings.applyTarget }}</button>
          </div>
        </details>
      </template>
      <template #activity>
        <div v-if="attachmentsOpen" class="flex flex-wrap items-end gap-2 rounded-lg border border-line p-3">
          <label class="flex min-w-44 flex-col gap-1"><span class="label">{{ strings.instance }}</span><SelectMenu :model-value="sourceInstance" :options="instanceOptions" :disabled="busy" :aria-label="strings.instance" :placeholder="strings.instance" @update:model-value="changeInstance" /></label>
          <label v-if="sourceInstance && !external" class="flex min-w-44 flex-col gap-1"><span class="label">{{ strings.choose }}</span><SelectMenu :model-value="sourceFile" :options="fileOptions" searchable :disabled="busy || !canPrepare" :placeholder="strings.choose" :aria-label="strings.choose" @update:model-value="sourceFile = $event; attachmentsOpen = false; attach({ kind: 'installed', instanceId: sourceInstance, fileName: $event })" /></label>
          <button type="button" class="btn btn-ghost" @click="attachmentsOpen = false">{{ strings.dismiss }}</button>
        </div>
        <button type="button" v-if="workshopRequest" class="btn btn-ghost" :disabled="busy" @click="standalone">{{ strings.cancelSource }}</button>
        <div v-if="project" class="flex flex-col gap-3">
          <div v-if="project.needsSources && !hasProposal" class="rounded-lg border border-warn/40 p-3"><p class="mb-2">{{ strings.noSources }}</p><div class="flex flex-wrap gap-2"><button type="button" class="btn btn-primary" :disabled="busy" @click="recover">{{ strings.recover }}</button><button type="button" class="btn" :disabled="busy" @click="sources">{{ strings.attach }}</button></div><p class="mt-2 text-xs text-muted">{{ strings.recoverHint }}</p></div>
        <div v-if="hasProposal" class="card flex flex-col gap-2 border-accent/50 p-4">
          <h3 class="flex items-center gap-2 font-semibold"><Code2 :size="16" />{{ strings.review }} · {{ project.proposal.length + project.deletes.length }}</h3>
          <details v-for="f in project.proposal" :key="f.path"><summary class="selectable cursor-pointer break-all font-mono">{{ f.path }}</summary>
            <div class="grid min-w-0 gap-2 sm:grid-cols-2"><div class="min-w-0"><p class="label">{{ strings.before }}</p><pre class="selectable max-h-64 overflow-auto rounded bg-base p-2">{{ project.files.find(old => old.path === f.path)?.content ?? strings.added }}</pre></div><div class="min-w-0"><p class="label">{{ strings.after }}</p><pre class="selectable max-h-64 overflow-auto rounded bg-base p-2">{{ f.content }}</pre></div></div>
          </details>
          <p v-if="project.checkedProposal" role="status" class="text-ok">{{ strings.candidateBuilt }}</p>
          <p v-for="path in project.deletes" :key="path" class="break-all font-mono text-sm">{{ strings.deleted }}: {{ path }}</p>
          <div class="flex flex-wrap gap-2"><button type="button" class="btn btn-primary" :disabled="busy" @click="review(true)">{{ strings.accept }}</button><button type="button" class="btn" :disabled="busy" @click="review(false)">{{ strings.discard }}</button></div>
        </div>
        <div v-if="project.diagnostics" role="alert"><p class="font-semibold text-warn">{{ strings.diagnostics }}</p><pre class="selectable max-h-48 overflow-auto whitespace-pre-wrap rounded bg-base p-3">{{ project.diagnostics }}</pre><button type="button" v-if="!hasProposal && !message.trim()" class="btn mt-2" :disabled="busy" @click="prepareRepair">{{ language === 'ru' ? 'Подготовить запрос на исправление' : 'Prepare a repair request' }}</button></div>
          <details class="border-t border-line pt-2"><summary class="btn w-fit cursor-pointer">{{ strings.projectActions }}<ChevronDown :size="14" /></summary>
      <details class="card p-3"><summary class="btn w-fit cursor-pointer"><FileCode2 :size="15" aria-hidden="true" />{{ strings.context }} · {{ project.files.length }}<ChevronDown :size="14" aria-hidden="true" /></summary>
        <p class="mt-2 text-xs text-muted">{{ strings.share }}</p>
        <input v-model="fileFilter" class="input mt-2 w-full" :placeholder="strings.searchFiles" :aria-label="strings.searchFiles" />
        <div class="mt-2 max-h-48 overflow-auto"><button type="button" v-for="f in filteredFiles" :key="f.path" class="tool w-full justify-start break-all text-left font-mono text-[12px]" :class="selectedPath === f.path && 'tool-active'" :aria-pressed="selectedPath === f.path" @click="selectedPath = f.path">{{ f.path }}</button></div>
        <pre v-if="selectedFile" class="selectable mt-1 max-h-64 overflow-auto rounded bg-base p-3">{{ selectedFile.content }}</pre>
        <p v-for="dependency in project.dependencies" :key="dependency" class="break-all text-sm text-muted">{{ dependency }}</p>
        <p class="my-2 text-muted">{{ strings.attachHint }}</p><button type="button" class="btn" :disabled="busy" @click="project.files.length ? confirm = 'sources' : sources()">{{ strings.attach }}</button>
      </details>
        <details class="border-t border-line pt-3"><summary class="btn w-fit cursor-pointer"><Hammer :size="15" aria-hidden="true" />{{ strings.buildSection }}<ChevronDown :size="14" aria-hidden="true" /></summary>
          <div class="mt-2 flex flex-wrap items-center gap-2">
            <label class="w-full text-sm"><input v-model="allowNetwork" type="checkbox" :disabled="busy" /> {{ strings.network }}</label>
            <button type="button" v-if="!hasProposal" class="btn" :disabled="busy || targetMismatch" @click="build"><Hammer :size="15" />{{ strings.build }}</button>
            <button type="button" class="btn" :disabled="busy || targetMismatch || !ai?.configured" @click="verify">{{ strings.verify }}</button>
            <button type="button" v-if="project.built && !hasProposal" class="btn" :disabled="busy || targetMismatch" @click="saveJar"><Save :size="15" />{{ strings.export }}</button>
            <p v-if="ai?.configured" class="w-full break-all text-[12px] text-muted">{{ strings.verifyHint }} {{ ai.model }} · {{ ai.destination }}</p>
          </div>
        </details>
        <div v-if="project.built && !hasProposal && installChoices.length" class="flex flex-wrap items-end gap-2">
          <label class="flex min-w-44 flex-col gap-1"><span class="label">{{ strings.installTo }}</span><SelectMenu v-model="installTarget" :options="installChoices" :aria-label="strings.installTo" :disabled="busy" /></label>
          <button type="button" class="btn" :disabled="busy || targetMismatch || !matchingInstall" @click="confirm = 'install'">{{ strings.install }}</button>
        </div>
            <button type="button" class="btn btn-ghost" :disabled="busy || hasProposal || targetMismatch || project.needsSources" @click="exportProject">{{ strings.exportProject }}</button>
            <button type="button" class="btn btn-ghost" :disabled="busy" @click="emit('newSession')">{{ strings.close }}</button>
          </details>
        </div>
        <p v-if="error" role="alert" class="selectable break-words text-danger">{{ error }} <button v-if="project" type="button" class="btn" :disabled="busy" @click="emit('reopen')">{{ chatText[language].reopenSession }}</button></p><p v-if="notice" role="status" class="text-ok">{{ notice }}</p>
      </template>
      <template #hint>
        <p v-if="preparingLogs" role="status" class="mb-1.5 text-xs text-muted">{{ chatText[language].loadingFiles }}</p>
        <p v-else-if="!api.isTauri" class="mb-1.5 text-xs text-muted">{{ strings.desktopOnly }}</p>
        <p v-else-if="catalogRequested && loadingLoaders">{{ strings.loading }}</p>
        <p v-else-if="catalogRequested && target && loader && !loaderError && !loaderVersions.length">{{ strings.noLoaderVersions }}</p>
        <p v-else-if="loader && loaderVersions.length && !loaderVersion">{{ strings.chooseLoaderVersion }}</p>
        <p v-else-if="targetMismatch">{{ strings.targetMismatch }}</p>
      </template>
    </ChatFrame>
    <ConfirmDialog v-if="confirm === 'install'" :title="`${strings.installTo}: ${matchingInstall?.label}`" :text="strings.installHint" :confirm-label="strings.install" @close="confirm = null" @confirm="install" />
    <ConfirmDialog v-else-if="confirm" :title="confirm === 'sources' ? strings.attach : strings.replace" :text="confirm === 'sources' ? strings.attachHint : strings.replaceHint" :confirm-label="confirm === 'sources' ? strings.attach : strings.replaceAction" @close="cancelPrompt" @confirm="confirm === 'sources' ? sources() : startAttachment()" />
  </section>
</template>
