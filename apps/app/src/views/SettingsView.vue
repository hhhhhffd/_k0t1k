<script setup lang="ts">
import { open } from '@tauri-apps/plugin-dialog'
import { AppWindow, Bug, Check, Download, Coffee, ExternalLink, FolderOpen, FolderSync, HardDrive, Info, Link, MemoryStick, Palette, RefreshCw, RotateCcw, SlidersHorizontal, Terminal, Trash2, Zap } from '@lucide/vue'
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { clearOverlayHistory, clearProxyAuth, createShortcuts, deleteManagedJava, getSystemInfo, getUninstallPlan, isTauri, listManagedJava, listManagedJavaUsage, openDataDir, openLauncherFolder, openSharedFolder, proxyAuthStatus, saveProxyAuth, setDataDir, uninstall } from '../api/commands'
import { type JavaInstall, type ManagedJavaUsage, SHARED_FOLDERS, type SharedFolder, type SystemInfo, type UninstallPlan } from '../api/types'
import mascot from '../assets/mascot.png'
import CommandFields from '../components/fields/CommandFields.vue'
import MemoryFields from '../components/fields/MemoryFields.vue'
import WindowFields from '../components/fields/WindowFields.vue'
import ConfirmDialog from '../components/ConfirmDialog.vue'
import SelectMenu from '../components/SelectMenu.vue'
import ModalDialog from '../components/ModalDialog.vue'
import ThemeEditor from '../components/ThemeEditor.vue'
import ToggleSwitch from '../components/ToggleSwitch.vue'
import { LANGUAGES, t } from '../i18n'
import { useCustomizationStore } from '../stores/customization'
import { useInstancesStore } from '../stores/instances'
import { useLayoutStore } from '../stores/layout'
import { usePluginsStore } from '../stores/plugins'
import { autoScale, useSettingsStore } from '../stores/settings'
import { useTasksStore } from '../stores/tasks'
import { useUpdateStore } from '../stores/update'
import { openExternal } from '../utils/external'
import { formatRelative } from '../utils/format'
import { THEMES, themeVars } from '../utils/theme'

const REPORT_URL = 'https://discord.gg/zxnMAfUvJ'

const store = useSettingsStore()
const tasks = useTasksStore()
const instances = useInstancesStore()
const layout = useLayoutStore()
const update = useUpdateStore()
const plugins = usePluginsStore()
const pluginNames = { ratscan: 'RatScan', packconv: 'packconv', overlay: t.plugins.overlay, 'modpacks-migrator': 'Modpack Migrator' } as const
const migratorBusy = ref(false)
async function changeMigrator(action: () => Promise<void>) {
  if (migratorBusy.value) return
  migratorBusy.value = true
  try { await tasks.guard(action) } finally { migratorBusy.value = false }
}
const customization = useCustomizationStore()
const catOptions = computed(() => [
  { value: '', label: t.settings.noCat },
  { value: 'mascot', label: t.settings.mascotCat },
  ...customization.catPacks.map((p) => ({ value: p.id, label: p.name, hint: p.kind === 'video' ? t.settings.video : undefined })),
])
const fontOptions = computed(() => [
  { value: '', label: t.themes.fontDefault },
  // the family is quoted for the preview style; names come from the OS list, which has no quotes or backslashes
  ...(store.systemFonts ?? []).map((name) => ({ value: name, label: name, fontFamily: `"${name.replace(/["\\]/g, '')}"` })),
])
const iconSetOptions = computed(() => [
  { value: '', label: t.settings.builtinIcons },
  ...customization.iconSets.map((set) => ({ value: set.id, label: set.name, hint: `${Object.keys(set.files).length}` })),
])
const route = useRoute()
const router = useRouter()

const sectionIds = ['java', 'memory', 'jvm', 'window', 'commands', 'network', 'behavior', 'sharedFolders', 'appearance', 'storage', 'about'] as const
type Section = (typeof sectionIds)[number]
const sectionIcons = {
  java: Coffee,
  memory: MemoryStick,
  jvm: SlidersHorizontal,
  window: AppWindow,
  commands: Terminal,
  network: Link,
  behavior: Zap,
  sharedFolders: FolderSync,
  appearance: Palette,
  storage: HardDrive,
  about: Info,
} as const
const SECTION_KEY = 'k0t1k.settingsSection'
const asSection = (v: string | null | undefined) => (sectionIds.includes(v as Section) ? (v as Section) : null)
function storedSection() {
  try {
    return asSection(localStorage.getItem(SECTION_KEY))
  } catch {
    return null
  }
}
watch(() => route.hash, (hash) => { const next = asSection(hash.slice(1)); if (next) section.value = next })
// The hash survives a reload of the window; localStorage covers opening Settings without one.
const section = ref<Section>(asSection(route.hash.slice(1)) ?? storedSection() ?? 'java')
watch(
  section,
  (id) => {
    try {
      localStorage.setItem(SECTION_KEY, id)
    } catch {
      // storage unavailable: the hash alone keeps the section
    }
    if (route.hash !== `#${id}`) void router.replace({ hash: `#${id}` })
  },
  { immediate: true },
)

const system = ref<SystemInfo | null>(null)
const managed = ref<JavaInstall[]>([])
const javaUsage = ref<ManagedJavaUsage[]>([])
const javaToDelete = ref<{ install: JavaInstall; usage: ManagedJavaUsage } | null>(null)
const restartNeeded = ref(false)
const uninstallPlan = ref<UninstallPlan | null>(null)

const s = computed(() => store.settings)
const sectionOptions = computed(() => sectionIds.map((id) => ({ value: id, label: t.settings.sections[id] })))
const proxyTypes = [{ value: 'http', label: 'HTTP' }, { value: 'socks5', label: 'SOCKS5' }]
const proxyDraft = ref({ endpoint: s.value?.proxy.endpoint ?? '', passToMinecraft: s.value?.proxy.passToMinecraft ?? false })
const proxyError = ref('')
const changingProxy = ref(false)
let syncingProxyDraft = false
let proxyRevision = 0
let proxyTimer: ReturnType<typeof setTimeout> | undefined
const emptyProxyType = ref('http')
const proxyType = computed({
  get: () => proxyDraft.value.endpoint.match(/^(http|socks5):\/\//)?.[1] ?? emptyProxyType.value,
  set: (kind: string) => {
    if (!proxyTypes.some((type) => type.value === kind)) return
    emptyProxyType.value = kind
    const endpoint = proxyDraft.value.endpoint.replace(/^(http|socks5):\/\//, '')
    if (endpoint) proxyDraft.value.endpoint = `${kind}://${endpoint}`
  },
})
const draftEndpoint = computed(() => {
  const raw = proxyDraft.value.endpoint
  return raw && !raw.includes('://') ? `${proxyType.value}://${raw}` : raw
})
function normalizeProxyUrl() {
  proxyDraft.value.endpoint = draftEndpoint.value
}
function validProxy(endpoint: string, enabled: boolean) {
  if (!endpoint && !enabled) return true
  if (endpoint.trim() !== endpoint || endpoint.includes('@')) return false
  const match = endpoint.match(/^(http|socks5):\/\/(\[[^\]]+\]|[^/:?#]+):(\d+)\/?$/)
  if (!match || Number(match[3]) < 1 || Number(match[3]) > 65535) return false
  try {
    const url = new URL(endpoint)
    return !!url.hostname && !url.username && !url.password && !url.search && !url.hash && (url.pathname === '/' || url.pathname === '')
  } catch { return false }
}
async function persistProxy(revision: number, enabled?: boolean) {
  const committed = s.value?.proxy
  if (!committed) return false
  const { passToMinecraft } = proxyDraft.value
  const endpoint = draftEndpoint.value
  const valid = validProxy(endpoint, enabled ?? committed.enabled)
  try {
    if (valid) {
      const patch = {
        ...(endpoint !== committed.endpoint ? { endpoint } : {}),
        ...(passToMinecraft !== committed.passToMinecraft ? { passToMinecraft } : {}),
        ...(enabled !== undefined ? { enabled } : {}),
      }
      if (Object.keys(patch).length) await store.saveProxy(patch)
    } else if (enabled === false) {
      // Disable without saving an invalid draft or replacing a newer accepted address.
      await store.saveProxy({ enabled: false })
    }
    if (revision === proxyRevision) proxyError.value = valid ? '' : t.settings.proxyInvalid
    return valid
  } catch (error) {
    if (revision === proxyRevision) proxyError.value = `${t.settings.proxySaveError}: ${String(error)}`
    return false
  }
}
watch(proxyDraft, () => {
  if (syncingProxyDraft) return
  const revision = ++proxyRevision
  clearTimeout(proxyTimer)
  proxyError.value = ''
  proxyTimer = setTimeout(() => void persistProxy(revision), 400)
}, { deep: true, flush: 'sync' })
watch(() => s.value?.proxy, (next, previous) => {
  if (!next) return
  syncingProxyDraft = true
  if (proxyDraft.value.endpoint === (previous?.endpoint ?? '')) proxyDraft.value.endpoint = next.endpoint
  if (proxyDraft.value.passToMinecraft === (previous?.passToMinecraft ?? false)) proxyDraft.value.passToMinecraft = next.passToMinecraft
  syncingProxyDraft = false
}, { flush: 'sync' })
async function setProxyEnabled(enabled: boolean) {
  if (changingProxy.value) return
  changingProxy.value = true
  clearTimeout(proxyTimer)
  try { await persistProxy(++proxyRevision, enabled) }
  finally { changingProxy.value = false }
}
const authSupported = ref(false)
const authEndpoint = ref('')
const proxyUsername = ref('')
const proxyPassword = ref('')
const savingProxyAuth = ref(false)
const authenticatedProxy = computed(() => !!authEndpoint.value && s.value?.proxy.endpoint === authEndpoint.value && draftEndpoint.value === authEndpoint.value)
let authRevision = 0

watch(draftEndpoint, () => {
  // An unsaved password belongs to the address it was entered for.
  proxyUsername.value = ''
  proxyPassword.value = ''
}, { flush: 'sync' })
watch([section, () => s.value?.proxy.endpoint], async ([id, endpoint]) => {
  const revision = ++authRevision
  authEndpoint.value = ''
  if (id !== 'network' || endpoint === undefined) return
  const status = await tasks.guard(proxyAuthStatus)
  if (!status || revision !== authRevision) return
  authSupported.value = status.supported
  authEndpoint.value = status.configured ? endpoint : ''
}, { immediate: true })

async function updateProxyAuth(clear = false) {
  if (savingProxyAuth.value || !s.value) return
  savingProxyAuth.value = true
  try {
    if (!clear) clearTimeout(proxyTimer)
    const revision = proxyRevision
    if (!clear && (!(await persistProxy(revision)) || revision !== proxyRevision)) return
    const endpoint = s.value.proxy.endpoint
    const done = await tasks.guard(async () => {
      if (clear) await clearProxyAuth()
      else {
        await saveProxyAuth(endpoint, proxyUsername.value, proxyPassword.value)
      }
      return true
    })
    if (done) {
      ++authRevision
      authEndpoint.value = clear ? '' : endpoint
      proxyUsername.value = ''
      proxyPassword.value = ''
      tasks.toast(t.settings.proxyRestart, 'ok')
    }
  } finally { savingProxyAuth.value = false }
}

const themeTiles = computed(() => [
  ...THEMES.map((th) => ({ id: th.id as string, label: th.label, base: th.id, vars: {} as Record<string, string> })),
  ...[...(s.value?.ui.customThemes ?? []), ...store.themeFiles].map((c) => ({ id: c.id, label: c.name, base: c.base, vars: themeVars(c.colors) })),
])

const onGameLaunchOptions = Object.entries(t.settings.onGameLaunchOptions).map(([value, label]) => ({ value, label }))
const onCloseOptions = Object.entries(t.settings.onCloseOptions).map(([value, label]) => ({ value, label }))

/** The two settings only make sense together, so the page shows them as one switch. */
const autoJava = computed({
  get: () => !!s.value && s.value.java.autoSelect && s.value.java.autoDownload,
  set: (on: boolean) => {
    if (!s.value) return
    s.value.java.autoSelect = on
    s.value.java.autoDownload = on
  },
})
const usageOf = (j: JavaInstall) => javaUsage.value.find((u) => u.path === j.path)
const instanceNames = (ids: string[]) => ids.map((id) => instances.byId(id)?.name ?? id).join(', ')

async function clearHistory() {
  const done = await tasks.guard(async () => {
    await clearOverlayHistory()
    return true
  })
  if (done) tasks.toast(t.settings.overlayCleared, 'ok')
}

async function loadManagedJava() {
  managed.value = (await tasks.guard(listManagedJava)) ?? []
  javaUsage.value = (await tasks.guard(listManagedJavaUsage)) ?? []
}
/** A runtime nobody needs goes at once; one that some instance needs is deleted only after asking. */
async function removeJava(install: JavaInstall) {
  const usage = usageOf(install)
  if (!usage) return
  if (usage.usedBy.length) javaToDelete.value = { install, usage }
  else await deleteJava(usage)
}
async function deleteJava(usage: ManagedJavaUsage) {
  javaToDelete.value = null
  const done = await tasks.guard(() => deleteManagedJava(usage.dir).then(() => true))
  if (done) tasks.toast(t.settings.javaDeleted, 'ok')
  await loadManagedJava()
}

const downloadPercent = computed(() => {
  const task = tasks.tasks.find((x) => x.task === 'update' && !x.finished && !x.error)
  return task?.total ? Math.min(100, Math.round((task.done / task.total) * 100)) : null
})
const updateSummary = computed(() => {
  const status = update.status
  if (!status) return ''
  if (status.status === 'available') return t.update.available(status.release.version)
  if (status.delayed) return t.update.delayed
  return status.status === 'upToDate' ? t.update.upToDate : t.update.unavailable
})
const updateBlockedReason = computed(() => update.status?.installBlocked ?? '')

onMounted(async () => {
  // manual "Check now" only when the startup check is off
  if (!update.status && s.value?.updates.checkOnStartup) void update.check(false, true)
  system.value = (await tasks.guard(getSystemInfo)) ?? null
  await tasks.guard(plugins.load)
  void tasks.guard(store.loadSystemFonts)
  await loadManagedJava()
})

// Autosave: every edit of the settings object is persisted after a short pause.
let timer: ReturnType<typeof setTimeout> | undefined
watch(
  () => JSON.stringify(store.settings),
  (now, before) => {
    if (before === 'null' || now === before) return
    clearTimeout(timer)
    timer = setTimeout(() => void tasks.guard(store.save), 400)
  },
)

async function changeDataDir(reset: boolean) {
  // Outside Tauri there is no native dialog; the mock accepts a fake path.
  const picked = reset ? null : isTauri ? await open({ directory: true, multiple: false, title: t.settings.pickDataDir }) : 'D:\\k0t1k-data'
  if (!reset && typeof picked !== 'string') return
  const needsRestart = await tasks.guard(() => setDataDir(picked))
  if (needsRestart === undefined) return
  restartNeeded.value = needsRestart
  system.value = (await tasks.guard(getSystemInfo)) ?? system.value
}

async function makeShortcuts() {
  if (await tasks.guard(() => createShortcuts())) tasks.toast(t.settings.shortcutsCreated, 'ok')
}

async function askUninstall() {
  uninstallPlan.value = (await tasks.guard(getUninstallPlan)) ?? null
}

async function confirmUninstall() {
  uninstallPlan.value = null
  await tasks.guard(uninstall)
}

function setSharedDefault(folder: SharedFolder, on: boolean) {
  if (s.value) s.value.sharedFoldersDefault = SHARED_FOLDERS.filter((f) => (f === folder ? on : s.value!.sharedFoldersDefault.includes(f)))
}
</script>

<template>
  <div v-if="s" class="flex flex-col gap-4 p-4 sm:flex-row sm:gap-8 sm:p-6">
    <div class="sm:hidden">
      <SelectMenu :model-value="section" :options="sectionOptions" :aria-label="t.settings.title" @update:model-value="section = asSection($event) ?? section" />
    </div>
    <nav class="sticky top-6 hidden h-fit w-52 shrink-0 flex-col gap-1 sm:flex" :aria-label="t.settings.title">
      <h1 class="mb-2 px-3 text-xl font-bold">{{ t.settings.title }}</h1>
      <button
        v-for="id in sectionIds"
        :key="id"
        class="flex h-8 items-center gap-2.5 rounded-lg px-3 text-left font-medium transition-colors"
        :class="section === id ? 'bg-accent/15 text-accent' : 'text-fg hover:bg-hover'"
        @click="section = id"
      >
        <component :is="sectionIcons[id]" :size="16" class="text-icon" />
        {{ t.settings.sections[id] }}
      </button>
    </nav>

    <div class="flex min-w-0 max-w-5xl flex-1 flex-col gap-4">
      <h2 class="text-[17px] font-bold">{{ t.settings.sections[section] }}</h2>

      <template v-if="section === 'java'">
        <section class="card flex flex-col gap-3 p-4">
          <p class="text-muted">{{ t.settings.javaIntro }}</p>
          <label class="flex items-center gap-3">
            <ToggleSwitch v-model="autoJava" :label="t.settings.autoJava" />
            <span><span class="block font-medium">{{ t.settings.autoJava }}</span><span class="text-[12px] text-faint">{{ t.settings.autoJavaHint }}</span></span>
          </label>
          <div v-if="s.java.path" class="flex items-center gap-3 rounded-lg border border-warn/40 bg-warn/10 px-3 py-2 text-[12.5px] text-warn">
            <span class="min-w-0 flex-1">{{ t.settings.globalJavaForced }} <span class="font-mono break-all">{{ s.java.path }}</span></span>
            <button class="btn h-7 shrink-0" @click="s.java.path = null"><RotateCcw :size="14" />{{ t.settings.resetJava }}</button>
          </div>
          <p class="text-[12px] text-faint">{{ t.settings.javaPerInstance }}</p>
        </section>
        <section class="card p-4">
          <h3 class="section-title mb-2">{{ t.settings.managed }}</h3>
          <ul class="flex flex-col gap-1.5">
            <li v-for="j in managed" :key="j.path" class="flex items-center gap-3 rounded-lg bg-raised px-3 py-2">
              <span class="badge badge-accent">Java {{ j.major }}</span>
              <div class="min-w-0 flex-1">
                <div class="font-medium">{{ j.vendor }} {{ j.version }}</div>
                <div class="truncate text-[12px]" :class="usageOf(j)?.usedBy.length ? 'text-muted' : 'text-faint'">
                  {{ usageOf(j)?.usedBy.length ? t.settings.javaUsedBy(instanceNames(usageOf(j)!.usedBy)) : t.settings.javaUnused }}
                </div>
              </div>
              <button
                class="btn btn-ghost btn-icon shrink-0 text-danger"
                :disabled="!usageOf(j) || usageOf(j)!.running"
                :title="usageOf(j)?.running ? t.settings.javaRunning : t.common.delete"
                :aria-label="t.common.delete"
                @click="removeJava(j)"
              >
                <Trash2 :size="15" />
              </button>
            </li>
            <li v-if="!managed.length" class="text-faint">{{ t.settings.noManagedJava }}</li>
          </ul>
        </section>
        <ConfirmDialog
          v-if="javaToDelete"
          :title="t.settings.deleteJavaTitle(javaToDelete.install.major)"
          :text="t.settings.deleteJavaText(instanceNames(javaToDelete.usage.usedBy))"
          @confirm="deleteJava(javaToDelete.usage)"
          @close="javaToDelete = null"
        />
      </template>

      <section v-else-if="section === 'memory'" class="card p-4"><MemoryFields v-model="s.memory" :total-ram-mib="system?.totalRamMib" /></section>

      <section v-else-if="section === 'jvm'" class="card p-4">
        <textarea v-model="s.jvmArgs" class="input font-mono" rows="4" :aria-label="t.settings.sections.jvm" />
      </section>

      <section v-else-if="section === 'window'" class="card p-4"><WindowFields v-model="s.window" /></section>

      <section v-else-if="section === 'commands'" class="card p-4"><CommandFields v-model="s.commands" /></section>

      <section v-else-if="section === 'network'" class="card flex flex-col gap-4 p-4">
        <label class="flex items-center gap-3">
          <ToggleSwitch :model-value="s.proxy.enabled" :label="t.settings.proxyEnable" :disabled="changingProxy || savingProxyAuth" :aria-busy="changingProxy" @update:model-value="setProxyEnabled" />
          <span class="font-medium">{{ t.settings.proxyEnable }}</span>
        </label>
        <div class="grid grid-cols-1 gap-2 sm:grid-cols-[9rem_1fr]">
          <div class="flex flex-col gap-1">
            <span class="font-medium">{{ t.settings.proxyType }}</span>
            <SelectMenu v-model="proxyType" :options="proxyTypes" :aria-label="t.settings.proxyType" :disabled="savingProxyAuth" />
          </div>
          <label class="flex flex-col gap-1">
            <span class="font-medium">{{ t.settings.proxyEndpoint }}</span>
            <input v-model.trim="proxyDraft.endpoint" :disabled="savingProxyAuth" :aria-invalid="proxyError === t.settings.proxyInvalid" :aria-describedby="proxyError ? 'proxy-error' : undefined" @blur="normalizeProxyUrl" class="input font-mono" :placeholder="`${proxyType}://127.0.0.1:7890`" autocomplete="off" spellcheck="false" />
          </label>
        </div>
        <p class="text-[12px] text-faint">{{ t.settings.proxyHint }}</p>
        <p v-if="proxyError" id="proxy-error" role="alert" class="text-[12px] text-danger">{{ proxyError }}</p>
        <div v-if="authSupported" class="flex flex-col gap-2 rounded-lg border border-line p-3">
          <p class="font-medium">{{ t.settings.proxyAuthentication }} <span v-if="authenticatedProxy" class="badge badge-ok">{{ t.settings.proxyAuthSaved }}</span></p>
          <div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
            <label class="flex flex-col gap-1"><span>{{ t.settings.proxyUsername }}</span><input v-model="proxyUsername" :disabled="savingProxyAuth" autocomplete="off" class="input" /></label>
            <label class="flex flex-col gap-1"><span>{{ t.settings.proxyPassword }}</span><input v-model="proxyPassword" :disabled="savingProxyAuth" type="password" autocomplete="new-password" class="input" /></label>
          </div>
          <div class="flex flex-wrap gap-2">
            <button class="btn" :disabled="savingProxyAuth || !proxyDraft.endpoint || !proxyUsername || !proxyPassword" @click="updateProxyAuth()">{{ t.settings.saveProxyAuth }}</button>
            <button v-if="authenticatedProxy" class="btn btn-ghost" :disabled="savingProxyAuth" @click="updateProxyAuth(true)">{{ t.settings.clearProxyAuth }}</button>
          </div>
          <p class="text-[12px] text-faint">{{ t.settings.proxyAuthHint }}</p>
        </div>
        <label class="flex items-start gap-3">
          <input :checked="s.proxy.enabled && !authenticatedProxy && proxyDraft.passToMinecraft" type="checkbox" :disabled="!s.proxy.enabled || authenticatedProxy || savingProxyAuth" @change="proxyDraft.passToMinecraft = ($event.target as HTMLInputElement).checked" />
          <span><span class="block font-medium">{{ t.settings.proxyMinecraft }}</span><span class="text-[12px] text-faint">{{ t.settings.proxyMinecraftHint }}</span></span>
        </label>
        <p class="text-[12px] text-muted">{{ t.settings.proxyRestart }}</p>
      </section>

      <template v-else-if="section === 'appearance'">
        <section class="card flex flex-col gap-2 p-4">
          <span><span class="block font-medium">{{ t.settings.uiMode }}</span><span class="text-[12px] text-faint">{{ t.settings.uiModeHint }}</span></span>
          <div class="flex gap-1 rounded-lg bg-raised p-1" role="radiogroup" :aria-label="t.settings.uiMode">
            <button
              v-for="mode in (['steam', 'classic'] as const)"
              :key="mode"
              role="radio"
              :aria-checked="layout.mode === mode"
              class="h-8 flex-1 rounded-md px-2 font-medium transition-colors"
              :class="layout.mode === mode ? 'bg-accent/15 text-accent' : 'text-muted hover:bg-hover hover:text-fg'"
              @click="layout.mode = mode"
            >{{ t.settings.uiModes[mode] }}</button>
          </div>
        </section>
        <section class="card flex flex-col gap-2 p-4">
          <span><span class="block font-medium">{{ t.settings.language }}</span><span class="text-[12px] text-faint">{{ t.settings.languageHint }}</span></span>
          <div class="flex gap-1 rounded-lg bg-raised p-1" role="radiogroup" :aria-label="t.settings.language">
            <button
              v-for="l in LANGUAGES"
              :key="l.id"
              role="radio"
              :aria-checked="s.ui.language === l.id"
              class="h-8 flex-1 rounded-md px-2 font-medium transition-colors"
              :class="s.ui.language === l.id ? 'bg-accent/15 text-accent' : 'text-muted hover:bg-hover hover:text-fg'"
              @click="store.setUi({ language: l.id })"
            >{{ l.label }}</button>
          </div>
        </section>
        <section class="card flex flex-col gap-2 p-4">
          <span><span class="block font-medium">{{ t.settings.windowControls }}</span><span class="text-[12px] text-faint">{{ t.settings.windowControlsHint }}</span></span>
          <div class="flex gap-1 rounded-lg bg-raised p-1" role="radiogroup" :aria-label="t.settings.windowControls">
            <button
              v-for="side in (['left', 'right'] as const)"
              :key="side"
              role="radio"
              :aria-checked="s.ui.windowControls === side"
              class="h-8 flex-1 rounded-md px-2 font-medium transition-colors"
              :class="s.ui.windowControls === side ? 'bg-accent/15 text-accent' : 'text-muted hover:bg-hover hover:text-fg'"
              @click="store.setUi({ windowControls: side })"
            >{{ side === 'left' ? t.settings.windowControlsLeft : t.settings.windowControlsRight }}</button>
          </div>
        </section>
        <section class="card flex flex-col gap-2 p-4">
          <span><span class="block font-medium">{{ t.settings.scale }}</span><span class="text-[12px] text-faint">{{ t.settings.scaleHint(autoScale()) }}</span></span>
          <div class="flex flex-wrap gap-1 rounded-lg bg-raised p-1" role="radiogroup" :aria-label="t.settings.scale">
            <button
              v-for="option in ([null, 100, 125, 150, 175, 200] as const)"
              :key="String(option)"
              role="radio"
              :aria-checked="(s.ui.scale ?? null) === option"
              class="h-8 flex-1 rounded-md px-2 font-medium transition-colors"
              :class="(s.ui.scale ?? null) === option ? 'bg-accent/15 text-accent' : 'text-muted hover:bg-hover hover:text-fg'"
              @click="store.setUi({ scale: option })"
            >{{ option === null ? t.settings.scaleAuto : `${option}%` }}</button>
          </div>
        </section>
        <section class="card p-4">
          <h3 class="section-title mb-3">{{ t.settings.theme }}</h3>
          <div class="grid grid-cols-2 gap-3">
            <button
              v-for="th in themeTiles"
              :key="th.id"
              :data-theme="th.base"
              class="overflow-hidden rounded-xl border-2 text-left transition-colors"
              :class="s.ui.theme === th.id ? 'border-accent' : 'border-line hover:border-faint'"
              :aria-pressed="s.ui.theme === th.id"
              :style="{ ...th.vars, background: 'var(--c-base)', color: 'var(--c-fg)' }"
              @click="store.setUi({ theme: th.id })"
            >
              <div class="flex h-20">
                <div class="w-1/4" style="background: var(--c-surface); border-right: 1px solid var(--c-line)">
                  <div class="m-2 h-1.5 rounded" style="background: var(--c-accent)" />
                  <div class="m-2 h-1.5 rounded" style="background: var(--c-line)" />
                  <div class="m-2 h-1.5 rounded" style="background: var(--c-line)" />
                </div>
                <div class="flex-1 p-2">
                  <div class="mb-1.5 h-2 w-1/2 rounded" style="background: var(--c-fg)" />
                  <div class="flex gap-1.5">
                    <div class="h-9 flex-1 rounded" style="background: var(--c-raised); border: 1px solid var(--c-line)" />
                    <div class="h-9 flex-1 rounded" style="background: var(--c-raised); border: 1px solid var(--c-line)" />
                  </div>
                  <div class="mt-1.5 h-3 w-1/3 rounded" style="background: var(--c-accent)" />
                </div>
              </div>
              <div class="flex items-center justify-between px-3 py-2" style="background: var(--c-surface)">
                <span class="font-medium">{{ th.label }}</span>
                <Check v-if="s.ui.theme === th.id" :size="15" style="color: var(--c-accent)" />
              </div>
            </button>
          </div>
          <div class="mt-4 grid grid-cols-1 items-center gap-2 sm:grid-cols-[160px_1fr] sm:gap-x-3">
            <span><span class="label block">{{ t.themes.font }}</span><span class="text-[12px] text-faint">{{ t.themes.fontHint }}</span></span>
            <SelectMenu
              :model-value="s.ui.font ?? ''"
              :options="fontOptions"
              searchable
              :search-placeholder="t.themes.fontSearch"
              :aria-label="t.themes.font"
              @update:model-value="store.setUi({ font: $event || null })"
            />
          </div>
        </section>
        <ThemeEditor />
        <section class="card flex flex-col gap-4 p-4">
          <div class="flex items-center justify-between">
            <h3 class="section-title">{{ t.settings.customization }}</h3>
            <button class="btn h-7" @click="customization.refresh()"><RotateCcw :size="14" />{{ t.settings.rescanFolders }}</button>
          </div>
          <div class="grid grid-cols-1 items-center gap-x-3 gap-y-3 sm:grid-cols-[160px_1fr_auto]">
            <span class="label">{{ t.settings.catPack }}</span>
            <SelectMenu :model-value="s.ui.catPack ?? ''" :options="catOptions" :aria-label="t.settings.catPack" @update:model-value="store.setUi({ catPack: $event || null })" />
            <button class="btn h-8" @click="tasks.guard(() => openLauncherFolder('catpacks'))"><FolderOpen :size="14" />{{ t.settings.openFolder }}</button>
            <span class="label">{{ t.settings.iconSet }}</span>
            <SelectMenu :model-value="s.ui.iconSet ?? ''" :options="iconSetOptions" :aria-label="t.settings.iconSet" @update:model-value="store.setUi({ iconSet: $event || null })" />
            <button class="btn h-8" @click="tasks.guard(() => openLauncherFolder('iconsets'))"><FolderOpen :size="14" />{{ t.settings.openFolder }}</button>
            <span class="label">{{ t.settings.themeFiles }}</span>
            <span class="text-[12px] text-faint">{{ t.settings.themeFilesHint(store.themeFiles.length) }}</span>
            <button class="btn h-8" @click="tasks.guard(() => openLauncherFolder('themes'))"><FolderOpen :size="14" />{{ t.settings.openFolder }}</button>
          </div>
          <p class="text-[12px] text-faint">{{ t.settings.customizationHint }}</p>
        </section>
        <section class="card flex items-center gap-3 p-4">
          <ToggleSwitch :model-value="s.ui.liteMode" :label="t.settings.lite" @update:model-value="store.setUi({ liteMode: $event })" />
          <span><span class="block font-medium">{{ t.settings.lite }}</span><span class="text-[12px] text-faint">{{ t.settings.liteHint }}</span></span>
        </section>
      </template>

      <section v-else-if="section === 'behavior'" class="card flex flex-col gap-4 p-4">
        <!-- Linux has no tray, so the window always stays open and closing it exits -->
        <template v-if="system?.os !== 'linux'">
        <div class="flex flex-col gap-2">
          <span><span class="block font-medium">{{ t.settings.onGameLaunch }}</span><span class="text-[12px] text-faint">{{ t.settings.onGameLaunchHint }}</span></span>
          <div class="flex gap-1 rounded-lg bg-raised p-1" role="radiogroup" :aria-label="t.settings.onGameLaunch">
            <button
              v-for="o in onGameLaunchOptions"
              :key="o.value"
              role="radio"
              :aria-checked="s.behavior.onGameLaunch === o.value"
              class="h-8 flex-1 rounded-md px-2 font-medium transition-colors"
              :class="s.behavior.onGameLaunch === o.value ? 'bg-accent/15 text-accent' : 'text-muted hover:bg-hover hover:text-fg'"
              @click="s.behavior.onGameLaunch = o.value as typeof s.behavior.onGameLaunch"
            >{{ o.label }}</button>
          </div>
          <p class="text-[12px] text-muted">{{ t.settings.onGameLaunchExplain[s.behavior.onGameLaunch] }}</p>
        </div>
        <div class="flex flex-col gap-2">
          <span><span class="block font-medium">{{ t.settings.onClose }}</span><span class="text-[12px] text-faint">{{ t.settings.onCloseHint }}</span></span>
          <div class="flex gap-1 rounded-lg bg-raised p-1" role="radiogroup" :aria-label="t.settings.onClose">
            <button
              v-for="o in onCloseOptions"
              :key="o.value"
              role="radio"
              :aria-checked="s.behavior.onClose === o.value"
              class="h-8 flex-1 rounded-md px-2 font-medium transition-colors"
              :class="s.behavior.onClose === o.value ? 'bg-accent/15 text-accent' : 'text-muted hover:bg-hover hover:text-fg'"
              @click="s.behavior.onClose = o.value as typeof s.behavior.onClose"
            >{{ o.label }}</button>
          </div>
        </div>
        </template>
        <div class="flex items-center gap-4">
          <span class="min-w-0 flex-1"><span class="block font-medium">{{ t.settings.discord }}</span><span class="text-[12px] text-faint">{{ t.settings.discordHint }}</span></span>
          <ToggleSwitch v-model="s.discord.enabled" :label="t.settings.discord" />
        </div>
        <div class="flex items-center gap-4">
          <span class="min-w-0 flex-1"><span class="block font-medium">{{ t.settings.overlay }}</span><span class="text-[12px] text-faint">{{ t.settings.overlayHint }}</span></span>
          <ToggleSwitch v-model="s.overlay.enabled" :label="t.settings.overlay" />
        </div>
        <p class="rounded-lg border border-warn/40 bg-warn/10 px-3 py-2 text-[12.5px] text-warn">{{ t.settings.overlayPrivacy }}</p>
        <button class="btn w-fit" @click="clearHistory"><Trash2 :size="15" class="text-danger" />{{ t.settings.overlayClear }}</button>
      </section>

      <section v-else-if="section === 'sharedFolders'" class="card flex flex-col gap-3 p-4">
        <p class="text-[12px] text-faint">{{ t.settings.sharedDefaultsHint }}</p>
        <h3 class="text-[14px] font-semibold">{{ t.settings.sharedDefaults }}</h3>
        <div v-for="folder in SHARED_FOLDERS" :key="folder" class="flex items-center gap-3">
          <ToggleSwitch
            :model-value="s.sharedFoldersDefault.includes(folder)"
            :label="t.sharedFolder.names[folder]"
            @update:model-value="setSharedDefault(folder, $event)"
          />
          <span class="min-w-0 flex-1 font-medium">{{ t.sharedFolder.names[folder] }}</span>
          <button class="btn h-7" @click="tasks.guard(() => openSharedFolder(folder))"><FolderOpen :size="15" />{{ t.settings.open }}</button>
        </div>
      </section>

      <template v-else-if="section === 'storage'">
        <section v-if="system" class="card flex flex-col gap-3 p-4">
          <dl class="grid grid-cols-[130px_1fr] items-baseline gap-y-2">
            <dt class="text-faint">{{ t.settings.dataDir }}</dt>
            <dd class="selectable font-mono text-[12px] break-all">{{ system.dataDir }}</dd>
            <dt class="text-faint">{{ t.settings.mode }}</dt>
            <dd>
              <span class="badge" :class="system.portable ? 'badge-accent' : ''">{{ system.portable ? t.settings.portable : t.settings.installed }}</span>
              <span class="ml-2 text-[12px] text-faint">{{ system.portable ? t.settings.portableHint : t.settings.installedHint }}</span>
            </dd>
            <dt class="text-faint">{{ t.settings.exeDir }}</dt>
            <dd class="selectable font-mono text-[12px] break-all">{{ system.exeDir }}</dd>
          </dl>
          <div class="flex flex-wrap gap-2">
            <button class="btn" @click="tasks.guard(openDataDir)"><FolderOpen :size="15" />{{ t.settings.openFolder }}</button>
            <!-- the override file lives next to the executable, which is read-only inside an AppImage -->
            <template v-if="system.os === 'windows'">
              <button class="btn" @click="changeDataDir(false)">{{ t.settings.changeDataDir }}</button>
              <button class="btn btn-ghost" @click="changeDataDir(true)"><RotateCcw :size="15" />{{ t.settings.resetDataDir }}</button>
            </template>
          </div>
          <!-- shortcuts and uninstall are implemented on Windows only -->
          <div v-if="system.os === 'windows'" class="flex flex-wrap gap-2 border-t border-line pt-3">
            <button class="btn" @click="makeShortcuts"><Link :size="15" />{{ t.settings.createShortcuts }}</button>
            <button class="btn btn-danger" @click="askUninstall"><Trash2 :size="15" />{{ t.settings.uninstall }}</button>
          </div>
        </section>
        <p v-if="restartNeeded" class="rounded-lg border border-warn/50 bg-warn/10 px-4 py-3 text-warn" role="status">{{ t.settings.restartNotice }}</p>
      </template>

      <template v-else-if="section === 'about'">
      <section class="card flex items-start gap-4 p-4">
        <img :src="mascot" alt="" class="pixelated size-20" />
        <div class="flex flex-col gap-1">
          <div class="flex items-center gap-2">
            <span class="font-mono text-xl font-bold">_k0t1k</span>
            <span class="badge badge-accent">{{ t.settings.openBeta }}</span>
          </div>
          <p class="text-muted">{{ t.settings.aboutText }}</p>
          <p class="text-[12px] text-faint">{{ t.settings.openBetaHint }}</p>
          <dl v-if="system" class="mt-2 grid grid-cols-[110px_1fr] gap-y-1 text-muted">
            <dt class="text-faint">{{ t.settings.version }}</dt><dd>{{ system.appVersion }}</dd>
            <dt class="text-faint">{{ t.settings.system }}</dt><dd>{{ system.os }}</dd>
            <dt class="text-faint">{{ t.settings.dataDir }}</dt><dd class="selectable font-mono text-[12px]">{{ system.dataDir }}</dd>
          </dl>
          <div class="mt-2">
            <button class="btn" @click="openExternal(REPORT_URL)"><Bug :size="15" />{{ t.settings.reportProblem }}</button>
          </div>
        </div>
      </section>
      <section class="card flex flex-col gap-3 p-4">
        <h3 class="text-[14px] font-semibold">{{ t.update.title }}</h3>
        <div class="flex items-center gap-4">
          <span class="min-w-0 flex-1"><span class="block font-medium">{{ t.update.checkOnStartup }}</span><span class="text-[12px] text-faint">{{ t.update.checkOnStartupHint }}</span></span>
          <ToggleSwitch v-if="s" v-model="s.updates.checkOnStartup" :label="t.update.checkOnStartup" />
        </div>
        <div class="flex items-center gap-3">
          <button class="btn" :disabled="update.checking || update.installing" @click="update.check(true)">
            <RefreshCw :size="15" :class="{ 'animate-spin': update.checking }" />{{ update.checking ? t.update.checking : t.update.checkNow }}
          </button>
          <span :class="update.status?.delayed ? 'text-warn' : 'text-muted'" role="status">{{ updateSummary }}</span>
        </div>
        <template v-if="update.release">
          <div class="flex items-center gap-3">
            <button class="btn" @click="openExternal(update.release.notesUrl)"><ExternalLink :size="15" />{{ t.update.notes }}</button>
            <button class="btn btn-primary" :disabled="update.installing || !!updateBlockedReason" @click="update.install()">
              <Download :size="15" />{{ update.installing ? t.update.installing : t.update.install }}
            </button>
            <div v-if="update.installing" class="h-1.5 flex-1 overflow-hidden rounded-full bg-raised" role="progressbar" :aria-label="t.update.installing" :aria-valuenow="downloadPercent ?? undefined" aria-valuemax="100">
              <div class="h-full rounded-full bg-accent transition-[width]" :style="{ width: `${downloadPercent ?? 100}%` }" />
            </div>
            <span v-else-if="updateBlockedReason" class="text-[12px] text-warn">{{ updateBlockedReason }}</span>
          </div>
        </template>
        <p v-if="update.error" class="selectable rounded-lg border border-danger/50 bg-danger/10 px-3 py-2 text-[12px] break-words text-danger" role="alert">{{ update.error }}</p>
      </section>
      <section class="card flex flex-col gap-3 p-4">
        <h3 class="text-[14px] font-semibold">{{ t.plugins.title }}</h3>
        <p class="text-[12px] text-faint">{{ t.plugins.intro }}</p>
        <ul class="flex flex-col gap-2">
          <li v-for="plugin in plugins.list" :key="plugin.id" class="rounded-lg border border-line bg-raised p-3">
            <div class="flex items-center gap-2">
              <span class="font-semibold">{{ pluginNames[plugin.id] }}</span>
              <span class="badge">{{ plugin.version }}</span>
              <span class="badge" :class="plugin.source === 'installed' ? 'badge-accent' : ''">{{ t.plugins.sources[plugin.source] }}</span>
              <span class="ml-auto text-[12px] text-faint">{{ t.plugins.lastCheck }}: {{ plugin.lastCheck ? formatRelative(plugin.lastCheck) : t.plugins.never }}</span>
            </div>
            <div v-if="plugin.id === 'modpacks-migrator'" class="mt-2 flex flex-wrap items-center gap-2">
              <p class="w-full text-[12px] text-faint">{{ t.plugins.migratorNotice }}</p>
              <button v-if="plugin.source === 'unavailable'" class="btn h-8" :disabled="migratorBusy" @click="changeMigrator(plugins.installMigrator)">{{ t.plugins.migratorInstall }}</button>
              <template v-else>
                <span class="text-[12px] text-faint">{{ plugin.enabled ? t.plugins.migratorEnabled : t.plugins.migratorDisabled }}</span>
                <button class="btn h-8" :disabled="migratorBusy" @click="changeMigrator(() => plugins.setMigratorEnabled(!plugin.enabled))">{{ plugin.enabled ? t.plugins.migratorDisable : t.plugins.migratorEnable }}</button>
              </template>
            </div>
            <p v-if="plugin.delayed" class="mt-2 rounded-lg border border-warn/50 bg-warn/10 px-3 py-2 text-[12px] break-words text-warn" role="status">{{ t.plugins.delayed }}</p>
            <p v-else-if="plugin.error" class="selectable mt-2 rounded-lg border border-danger/50 bg-danger/10 px-3 py-2 text-[12px] break-words text-danger" role="alert">{{ t.plugins.error }}: {{ plugin.error }}</p>
          </li>
        </ul>
      </section>
      </template>
    </div>
    <ModalDialog v-if="uninstallPlan" :title="t.settings.uninstallTitle" size="md" @close="uninstallPlan = null">
      <div class="flex flex-col gap-3">
        <p class="text-muted">{{ t.settings.uninstallIntro }}</p>
        <div class="flex flex-col gap-1">
          <span class="text-faint">{{ t.settings.uninstallFolders }}</span>
          <span v-for="folder in uninstallPlan.folders" :key="folder" class="selectable font-mono text-[12px] break-all">{{ folder }}</span>
        </div>
        <div v-if="uninstallPlan.shortcuts.length" class="flex flex-col gap-1">
          <span class="text-faint">{{ t.settings.uninstallShortcuts }}</span>
          <span v-for="lnk in uninstallPlan.shortcuts" :key="lnk" class="selectable font-mono text-[12px] break-all">{{ lnk }}</span>
        </div>
        <p class="text-[12px] text-faint">{{ t.settings.uninstallNote }}</p>
      </div>
      <template #footer>
        <button class="btn" @click="uninstallPlan = null">{{ t.common.cancel }}</button>
        <button class="btn btn-danger" @click="confirmUninstall">{{ t.settings.uninstall }}</button>
      </template>
    </ModalDialog>
  </div>
</template>
