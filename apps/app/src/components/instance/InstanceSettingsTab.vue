<script setup lang="ts">
import { open } from '@tauri-apps/plugin-dialog'
import { FolderOpen } from '@lucide/vue'
import { computed, onBeforeUnmount, onMounted, reactive, ref } from 'vue'
import { detectJava, fileUrl, isTauri, listManagedJava, openLauncherFolder } from '../../api/commands'
import { type Instance, type InstanceSettings, type JavaInstall, SHARED_FOLDERS, type SharedFolder } from '../../api/types'
import { t } from '../../i18n'
import { useCustomizationStore } from '../../stores/customization'
import { useInstancesStore } from '../../stores/instances'
import { useSettingsStore } from '../../stores/settings'
import { useTasksStore } from '../../stores/tasks'
import { clone } from '../../utils/format'
import { baseName } from '../../utils/useFileDrop'
import CommandFields from '../fields/CommandFields.vue'
import MemoryFields from '../fields/MemoryFields.vue'
import OverrideBlock from '../fields/OverrideBlock.vue'
import WindowFields from '../fields/WindowFields.vue'
import InstanceIcon, { INSTANCE_ICONS } from '../InstanceIcon.vue'
import SelectMenu from '../SelectMenu.vue'
import ToggleSwitch from '../ToggleSwitch.vue'

const props = defineProps<{ instance: Instance }>()
const store = useInstancesStore()
const settings = useSettingsStore()
const tasks = useTasksStore()
const customization = useCustomizationStore()

const global = computed(() => settings.settings)
const draft = reactive({
  icon: props.instance.icon,
  notes: props.instance.notes,
  joinServer: props.instance.joinServer ?? '',
  sharedFolders: [...props.instance.sharedFolders],
  settings: clone(props.instance.settings) as InstanceSettings,
})
const isShared = (folder: SharedFolder) => draft.sharedFolders.includes(folder)
function setShared(folder: SharedFolder, on: boolean) {
  draft.sharedFolders = SHARED_FOLDERS.filter((f) => (f === folder ? on : isShared(f)))
  markDirty(true)
}
const dirty = ref(false)
const SAVE_DELAY_MS = 500
let saveTimer: ReturnType<typeof setTimeout> | undefined
let saving = false
let editedWhileSaving = false
const justSaved = ref(false)
let savedTimer: ReturnType<typeof setTimeout> | undefined
/** Autosave: text edits are saved after a short pause, switches and pickers at once. */
function markDirty(immediate = false) {
  dirty.value = true
  clearTimeout(saveTimer)
  if (immediate) void save()
  else saveTimer = setTimeout(() => void save(), SAVE_DELAY_MS)
}

// Java the launcher downloaded plus installations found on the system, offered as quick choices for the override.
const javaInstalls = ref<JavaInstall[]>([])
function onSaveShortcut(e: KeyboardEvent) {
  // `code`, not `key`: on the Russian layout the S key reports 'ы'.
  if ((e.ctrlKey || e.metaKey) && e.code === 'KeyS') {
    e.preventDefault()
    if (dirty.value) void save()
  }
}
onMounted(() => window.addEventListener('keydown', onSaveShortcut))
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onSaveShortcut)
  clearTimeout(savedTimer)
  // Leaving the tab must not lose an edit that is still waiting for its pause.
  if (dirty.value) void save()
})

onMounted(async () => {
  const [managed, detected] = await Promise.all([tasks.guard(listManagedJava), tasks.guard(detectJava)])
  const seen = new Set<string>()
  javaInstalls.value = [...(managed ?? []), ...(detected ?? [])].filter((j) => !seen.has(j.path) && seen.add(j.path))
})
const javaOptions = computed(() =>
  javaInstalls.value.map((j) => ({ value: j.path, label: `Java ${j.major} — ${j.vendor} ${j.version}`, hint: j.path })),
)
function chooseJava(path: string) {
  if (!draft.settings.java) return
  draft.settings.java.path = path
  markDirty(true)
}

async function pickJava() {
  if (!isTauri || !draft.settings.java) return
  // Java on Linux and macOS is a `java` file without an extension, which an `exe` filter would hide
  const filters = navigator.userAgent.includes('Windows') ? [{ name: 'Java', extensions: ['exe'] }] : undefined
  const picked = await open({ multiple: false, directory: false, title: t.iset.pickJavaTitle, filters })
  if (typeof picked === 'string') {
    draft.settings.java.path = picked
    markDirty()
  }
}

const isCustomIcon = computed(() => draft.icon.startsWith('custom:'))

/** The picture is stored at once (like the file itself). */
async function pickIcon() {
  const picked = isTauri
    ? await open({ multiple: false, directory: false, title: t.iset.pickIconTitle, filters: [{ name: 'Image', extensions: ['png', 'jpg', 'jpeg', 'webp', 'gif'] }] })
    : 'C:\\Users\\Player\\Pictures\\icon.png'
  if (typeof picked !== 'string') return
  const saved = await tasks.guard(() => store.setIcon(props.instance.id, picked))
  if (saved) draft.icon = saved.icon
}

/** Icons from the launcher's icons folder are copied into the instance at once, like a picked file. */
async function useLibraryIcon(path: string) {
  const saved = await tasks.guard(() => store.setIcon(props.instance.id, path))
  if (saved) draft.icon = saved.icon
}

/** A built-in icon is applied at once too, without saving the other unsaved fields of the form. */
async function chooseIcon(key: string) {
  const { notes, joinServer, sharedFolders, settings } = props.instance
  const saved = await tasks.guard(() => store.updateSettings(props.instance.id, { icon: key, notes, joinServer, sharedFolders, settings }))
  if (saved) draft.icon = saved.icon
}

async function resetIcon() {
  const saved = await tasks.guard(() => store.resetIcon(props.instance.id))
  if (saved) draft.icon = saved.icon
}

/** Inactive values are displayed but never passed to the launcher's settings resolver. */
type OverrideKey = 'java' | 'memory' | 'jvmArgs' | 'window' | 'commands'
function overrideModel<K extends OverrideKey>(key: K, fromGlobal: () => InstanceSettings[K]) {
  return computed({
    get: () => draft.settings[key] != null,
    set: (on: boolean) => {
      const inactive = draft.settings.inactive ?? (draft.settings.inactive = {})
      if (on) {
        draft.settings[key] = inactive[key] ?? fromGlobal()
        delete inactive[key]
        if (!Object.keys(inactive).length) draft.settings.inactive = undefined
      } else {
        inactive[key] = draft.settings[key]
        draft.settings[key] = undefined
      }
      markDirty(true)
    },
  })
}
const javaOn = overrideModel('java', () => clone(global.value!.java))
const memoryOn = overrideModel('memory', () => clone(global.value!.memory))
const jvmOn = overrideModel('jvmArgs', () => global.value?.jvmArgs ?? '')
const windowOn = overrideModel('window', () => clone(global.value!.window))
const commandsOn = overrideModel('commands', () => clone(global.value!.commands))

const overlayOptions = computed(() => [
  { value: null, label: t.iset.overlayGlobal(global.value?.overlay.enabled ? t.iset.overlayOn : t.iset.overlayOff) },
  { value: true, label: t.iset.overlayOn },
  { value: false, label: t.iset.overlayOff },
])

// Show the saved inactive value while inheriting, or the global value if none was saved.
const javaView = computed(() => draft.settings.java ?? draft.settings.inactive?.java ?? global.value?.java ?? { path: null, autoSelect: true, autoDownload: true })
const memoryView = computed(() => draft.settings.memory ?? draft.settings.inactive?.memory ?? global.value?.memory ?? { minMib: 512, maxMib: 4096, auto: false })
const windowView = computed(() => draft.settings.window ?? draft.settings.inactive?.window ?? global.value?.window ?? { width: 854, height: 480, maximized: false })
const commandsView = computed(() => draft.settings.commands ?? draft.settings.inactive?.commands ?? global.value?.commands ?? { preLaunch: '', postExit: '', wrapper: '' })

async function save() {
  clearTimeout(saveTimer)
  if (saving) {
    editedWhileSaving = true
    return
  }
  saving = true
  do {
    editedWhileSaving = false
    dirty.value = false
    const saved = await tasks.guard(() =>
      store.updateSettings(props.instance.id, {
        icon: draft.icon,
        notes: draft.notes,
        joinServer: draft.joinServer.trim() || null,
        sharedFolders: draft.sharedFolders,
        settings: clone(draft.settings),
      }),
    )
    if (saved) {
      justSaved.value = true
      clearTimeout(savedTimer)
      savedTimer = setTimeout(() => (justSaved.value = false), 1800)
    } else {
      // The error is already shown; the edit stays pending until the next change or leaving the tab retries it.
      dirty.value = true
      editedWhileSaving = false
    }
  } while (editedWhileSaving)
  saving = false
}
</script>

<template>
  <!-- Section cards flow into two columns when the tab is wide enough, one column otherwise. -->
  <div v-if="global" class="@container" @input.capture="markDirty()" @change.capture="markDirty()">
    <p class="mb-1 h-4 text-right text-[12px] text-ok transition-opacity" :class="justSaved ? 'opacity-100' : 'opacity-0'" role="status">{{ justSaved ? t.iset.saved : '' }}</p>
    <div class="columns-1 gap-3 pb-4 @4xl:columns-2 [&>section]:mb-3 [&>section]:break-inside-avoid">
    <section class="card flex flex-col gap-3 p-4">
      <h3 class="text-[14px] font-semibold">{{ t.iset.general }}</h3>
      <div class="flex items-center gap-2">
        <InstanceIcon :icon="draft.icon" :instance-id="instance.id" :size="48" />
        <button class="btn" @click="pickIcon">{{ t.iset.pickIcon }}</button>
        <button v-if="isCustomIcon" class="btn btn-ghost" @click="resetIcon">{{ t.iset.resetIcon }}</button>
      </div>
      <div class="flex flex-wrap gap-1.5" role="group" :aria-label="t.iset.icon">
        <button
          v-for="key in Object.keys(INSTANCE_ICONS)"
          :key="key"
          class="rounded-md p-0.5"
          :class="draft.icon === key ? 'bg-accent/30 ring-2 ring-accent' : 'hover:bg-hover'"
          :aria-label="key"
          @click="chooseIcon(key)"
        >
          <InstanceIcon :icon="key" :size="32" />
        </button>
      </div>
      <div class="flex flex-wrap items-center gap-1.5" role="group" :aria-label="t.iset.iconLibrary">
        <button
          v-for="path in customization.iconLibrary"
          :key="path"
          class="rounded-md p-0.5 hover:bg-hover"
          :title="baseName(path)"
          :aria-label="baseName(path)"
          @click="useLibraryIcon(path)"
        >
          <img :src="fileUrl(path)" alt="" class="size-8 rounded object-cover" />
        </button>
        <button class="btn btn-ghost h-8 text-[12px] text-muted" @click="tasks.guard(() => openLauncherFolder('icons'))">
          <FolderOpen :size="14" />{{ customization.iconLibrary.length ? t.iset.iconLibrary : t.iset.iconLibraryEmpty }}
        </button>
      </div>
      <label class="flex flex-col gap-1">
        <span class="label">{{ t.iset.notes }}</span>
        <textarea v-model="draft.notes" class="input" rows="2" />
      </label>
      <label class="flex flex-col gap-1">
        <span class="label">{{ t.iset.joinServer }}</span>
        <input v-model="draft.joinServer" class="input font-mono" placeholder="play.example.org:25565" />
        <span class="text-[12px] text-faint">{{ t.iset.joinServerHint }}</span>
      </label>
    </section>

    <section class="card flex flex-col gap-3 p-4">
      <h3 class="text-[14px] font-semibold">{{ t.iset.sharedFolders }}</h3>
      <p class="text-[12px] text-faint">{{ t.iset.sharedFoldersHint }}</p>
      <label v-for="folder in SHARED_FOLDERS" :key="folder" class="flex items-center gap-3">
        <ToggleSwitch
          :model-value="isShared(folder)"
          :label="t.sharedFolder.names[folder]"
          @update:model-value="setShared(folder, $event)"
        />
        <span class="font-medium">{{ t.sharedFolder.names[folder] }}</span>
      </label>
    </section>

    <section class="card flex flex-col gap-2 p-4">
      <span><span class="block text-[14px] font-semibold">{{ t.settings.overlay }}</span><span class="text-[12px] text-faint">{{ t.settings.overlayHint }}</span></span>
      <div class="flex gap-1 rounded-lg bg-raised p-1" role="radiogroup" :aria-label="t.settings.overlay">
        <button
          v-for="o in overlayOptions"
          :key="String(o.value)"
          role="radio"
          :aria-checked="(draft.settings.overlay ?? null) === o.value"
          class="h-8 flex-1 rounded-md px-2 font-medium transition-colors"
          :class="(draft.settings.overlay ?? null) === o.value ? 'bg-accent/15 text-accent' : 'text-muted hover:bg-hover hover:text-fg'"
          @click="((draft.settings.overlay = o.value), markDirty(true))"
        >{{ o.label }}</button>
      </div>
    </section>

    <section class="card divide-y divide-line p-4">
      <OverrideBlock v-model="javaOn" :title="t.iset.java">
        <template #default="{ disabled }">
          <div class="flex gap-2">
            <input
              class="input flex-1 font-mono"
              :value="javaView.path ?? ''"
              :disabled="disabled"
              :placeholder="t.iset.javaPathPlaceholder"
              @input="draft.settings.java && ((draft.settings.java.path = ($event.target as HTMLInputElement).value || null), markDirty())"
            />
            <button class="btn" :disabled="disabled" @click="pickJava">{{ t.iset.browse }}</button>
          </div>
          <SelectMenu
            v-if="javaOptions.length"
            class="mt-2"
            :model-value="javaView.path ?? ''"
            :options="javaOptions"
            :disabled="disabled"
            :placeholder="t.iset.javaPickInstalled"
            :aria-label="t.iset.javaPickInstalled"
            @update:model-value="chooseJava"
          />
        </template>
      </OverrideBlock>

      <OverrideBlock v-model="memoryOn" :title="t.iset.memory">
        <template #default="{ disabled }">
          <MemoryFields
            :model-value="memoryView"
            :disabled="disabled"
            @update:model-value="((draft.settings.memory = $event), markDirty())"
          />
        </template>
      </OverrideBlock>

      <OverrideBlock v-model="jvmOn" :title="t.iset.jvmArgs">
        <template #default="{ disabled }">
          <textarea
            class="input font-mono"
            rows="2"
            :disabled="disabled"
            :value="draft.settings.jvmArgs ?? draft.settings.inactive?.jvmArgs ?? global.jvmArgs"
            @input="draft.settings.jvmArgs = ($event.target as HTMLTextAreaElement).value"
          />
        </template>
      </OverrideBlock>

      <OverrideBlock v-model="windowOn" :title="t.iset.window">
        <template #default="{ disabled }"><WindowFields :model-value="windowView" :disabled="disabled" /></template>
      </OverrideBlock>

      <OverrideBlock v-model="commandsOn" :title="t.iset.commands">
        <template #default="{ disabled }"><CommandFields :model-value="commandsView" :disabled="disabled" /></template>
      </OverrideBlock>
    </section>

    </div>
  </div>
</template>
