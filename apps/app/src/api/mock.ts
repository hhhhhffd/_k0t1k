// In-browser mock backend, used automatically when the app runs outside Tauri.
// It implements the same commands/events as the Rust side so the UI can be developed in a browser.
import type {
  AiSettings, AiProvider,
  Account,
  ClientId,
  ContentFilterOptions,
  AddFilesReport,
  AvailableUpdate,
  BlockedFile,
  BlockedScan,
  DeviceCodeInfo,
  AccountImportResult,
  ElybyLoginResult,
  DragDropEvent,
  ExportEntry,
  ExportRequest,
  PackExportReport,
  CreateInstanceRequest,
  FtbPack,
  CatPack,
  IconSet,
  ThemeFiles,
  ManagedJavaUsage,
  FtbVersion,
  GameLogBatch,
  GameLogLine,
  GlobalSettings,
  Instance,
  InstanceComponent,
  GameCrashed,
  InstanceRunState,
  InstanceSettingsUpdate,
  InstallReport,
  JavaInstall,
  LoaderId,
  LoaderVersion,
  LocalResource,
  LocalResourceKind,
  MinecraftVersion,
  ModpackImport,
  OnboardingInfo,
  PrismInstanceInfo,
  Platform,
  LoginStage,
  ProgressEvent,
  ProjectVersion,
  CrashInfo,
  RunSession,
  UploadedLog,
  RunState,
  Screenshot,
  SearchHit,
  SearchPage,
  SearchQuery,
  GameOption,
  Server,
  ServerStatus,
  SessionId,
  SystemInfo,
  UpdateStatus,
  UninstallPlan,
  VersionFilter,
  World,
} from './types'
import { CLIENT_UIDS, COMPONENT_MINECRAFT, LOADER_UIDS } from './types'
import { installTestHook, pluginCommand, type PluginMockContext } from './mockPlugins'
import type { ChatSession, SessionData } from './chatSessions'

type Args = Record<string, unknown>
const listeners = new Map<string, Set<(payload: unknown) => void>>()
// JSON round-trip: unlike structuredClone it accepts Vue reactive proxies, and matches real IPC
const clone = <T,>(v: T): T => JSON.parse(JSON.stringify(v)) as T
const sleep =(ms: number) => new Promise<void>((r) => setTimeout(r, ms))
const daysAgo = (d: number) => new Date(Date.now() - d * 86_400_000).toISOString()
let idCounter = 100
const nextId = (prefix: string) => `${prefix}-${++idCounter}`

function emit(event: string, payload: unknown) {
  listeners.get(event)?.forEach((cb) => cb(payload))
}
const emitProgress = (e: ProgressEvent) => emit('progress', e)

async function fakeTask(task: string, title: string, stages: string[], stepMs = 350) {
  for (const [i, stage] of stages.entries()) {
    emitProgress({ task, title, stage, done: i, total: stages.length })
    await sleep(stepMs)
  }
  emitProgress({ task, title, stage: 'Готово', done: stages.length, total: stages.length, finished: true })
}

// ---- versions ----
const MC: [string, string, string][] = [
  ['1.21.4', 'release', '2024-12-03'], ['1.21.3', 'release', '2024-10-23'], ['1.21.1', 'release', '2024-08-08'],
  ['1.21', 'release', '2024-06-13'], ['1.20.6', 'release', '2024-04-29'], ['1.20.4', 'release', '2023-12-07'],
  ['1.20.1', 'release', '2023-06-12'], ['1.19.4', 'release', '2023-03-14'], ['1.19.2', 'release', '2022-08-05'],
  ['1.18.2', 'release', '2022-02-28'], ['1.17.1', 'release', '2021-07-06'], ['1.16.5', 'release', '2021-01-15'],
  ['1.12.2', 'release', '2017-09-18'], ['1.8.9', 'release', '2015-12-09'], ['1.7.10', 'release', '2014-06-26'],
  ['25w06a', 'snapshot', '2025-02-05'], ['25w05a', 'snapshot', '2025-01-29'], ['24w46a', 'snapshot', '2024-11-13'],
  ['1.19_deep_dark_experimental_snapshot-1', 'experiment', '2022-02-16'],
  ['1.5.2', 'release', '2013-04-25'], ['b1.7.3', 'old_beta', '2011-07-08'], ['b1.6.6', 'old_beta', '2011-05-31'],
  ['a1.2.6', 'old_alpha', '2010-12-03'], ['a1.1.2_01', 'old_alpha', '2010-09-23'],
]
const ftbPacks: FtbPack[] = [
  { id: 126, name: 'FTB StoneBlock 3', summary: 'Выживание в мире из камня', authors: ['FTB'], iconUrl: null, installs: 4_200_000, updated: daysAgo(12), tags: ['Skyblock'] },
  { id: 125, name: 'FTB Evolution', summary: 'Кухня из технических и магических модов', authors: ['FTB'], iconUrl: null, installs: 1_900_000, updated: daysAgo(40), tags: ['Tech', 'Magic'] },
  { id: 105, name: 'FTB OceanBlock', summary: 'Выживание посреди океана', authors: ['FTB'], iconUrl: null, installs: 2_600_000, updated: daysAgo(200), tags: ['Survival'] },
]

const minecraftVersions: MinecraftVersion[] = MC.map(([version, type, t], i) => ({
  version, type, releaseTime: new Date(t).toISOString(), recommended: i === 0,
})).sort((a, b) => b.releaseTime.localeCompare(a.releaseTime))

function loaderVersions(mc: string, loader: LoaderId): LoaderVersion[] {
  const seeds: Record<LoaderId, string[]> = {
    fabric: ['0.16.10', '0.16.9', '0.16.7', '0.15.11', '0.15.7'],
    quilt: ['0.27.1', '0.27.0', '0.26.4', '0.26.0'],
    forge: [`${mc}-54.0.16`, `${mc}-54.0.12`, `${mc}-53.0.40`, `${mc}-52.0.1`],
    neoForge: ['21.4.100', '21.4.80', '21.1.172', '21.1.100'],
  }
  if (mc.length > 7 && /[a-z]/.test(mc)) return []
  return seeds[loader].map((version, i) => ({
    version, type: null, releaseTime: daysAgo(20 + i * 40), recommended: i === 0,
  }))
}

// ---- settings ----
const SETTINGS_KEY = 'k0t1k.mock.settings'
/** `localStorage['k0t1k.mock.fresh'] = '1'` or `?fresh` in the URL simulates a fresh install: no accounts, no instances, no onboarding flags. */
const freshInstall = (() => {
  try {
    return localStorage.getItem('k0t1k.mock.fresh') === '1' || new URLSearchParams(location.search).has('fresh')
  } catch {
    return new URLSearchParams(location.search).has('fresh')
  }
})()
const defaultSettings: GlobalSettings = {
  java: { path: null, autoSelect: true, autoDownload: true },
  memory: { minMib: 512, maxMib: 4096, auto: false },
  jvmArgs: '-XX:+UseG1GC -XX:+ParallelRefProcEnabled',
  window: { width: 854, height: 480, maximized: false },
  commands: { preLaunch: '', postExit: '', wrapper: '' },
  env: {},
  playtime: { record: true, show: true, totalSecs: 0 },
  ui: { language: 'en', theme: 'k0t1k', liteMode: false, customThemes: [], windowControls: 'left' },
  behavior: { onGameLaunch: 'hide_to_tray', onClose: 'tray' },
  discord: { enabled: true },
  overlay: { enabled: false },
  updates: { checkOnStartup: true },
  proxy: { enabled: false, endpoint: '', passToMinecraft: false },
  onboarding: { keepPortableAt: null, createdShortcuts: [], welcomeDone: false, checklistHidden: false, instanceTourDone: false },
  sharedFoldersDefault: ['resourcepacks', 'shaderpacks'],
  accounts: [{ id: 'acc-1', name: 'k0t1k_player', kind: 'offline' }],
  selectedAccountId: 'acc-1',
  acceptedClientTerms: [],
}
function loadSettings(): GlobalSettings {
  try {
    const raw = localStorage.getItem(SETTINGS_KEY)
    if (raw) {
      const stored = JSON.parse(raw) as Partial<GlobalSettings>
      return { ...defaultSettings, ...stored, ui: { ...defaultSettings.ui, ...stored.ui }, updates: { ...defaultSettings.updates, ...stored.updates }, onboarding: { ...defaultSettings.onboarding, ...stored.onboarding } }
    }
  } catch {
    // mock only: fall back to defaults when storage is unavailable
  }
  return clone(defaultSettings)
}
let settings = loadSettings()
if (freshInstall) {
  settings = { ...settings, accounts: [], selectedAccountId: null, onboarding: { ...defaultSettings.onboarding } }
}
let mockLoginCancelled = false
let nextElybyAttempt = 0
let elybyAttempt: { id: number; running: boolean } | null = null

/** Adds (or updates) a fake premium account, like the backend does after a successful sign-in. */
function mockPremiumAccount(kind: 'microsoft' | 'elyby', name: string): Account {
  const id = `${kind === 'microsoft' ? 'ms' : 'elyby'}-${name.toLowerCase()}`
  const existing = settings.accounts.find((x) => x.id === id)
  if (existing) return existing
  const acc: Account = { id, name, kind }
  settings.accounts.push(acc)
  settings.selectedAccountId ??= acc.id
  persistSettings()
  return acc
}

function persistSettings() {
  try {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings))
  } catch {
    // mock only
  }
}

const javaInstalls: JavaInstall[] = [
  { path: 'C:\\Program Files\\Eclipse Adoptium\\jdk-21.0.5.11-hotspot\\bin\\javaw.exe', vendor: 'Eclipse Adoptium', version: '21.0.5', major: 21, arch: 'amd64', is64bit: true, source: 'system' },
  { path: 'C:\\Program Files\\Java\\jre1.8.0_431\\bin\\javaw.exe', vendor: 'Oracle', version: '1.8.0_431', major: 8, arch: 'amd64', is64bit: true, source: 'system' },
  { path: 'C:\\Program Files\\Microsoft\\jdk-17.0.13.11-hotspot\\bin\\javaw.exe', vendor: 'Microsoft', version: '17.0.13', major: 17, arch: 'amd64', is64bit: true, source: 'system' },
]
const managedJava: JavaInstall[] = [
  { path: '%APPDATA%\\_k0t1k\\java\\java-runtime-delta\\bin\\javaw.exe', vendor: 'Mojang', version: '21.0.3', major: 21, arch: 'amd64', is64bit: true, source: 'managed' },
  { path: '%APPDATA%\\_k0t1k\\java\\java-runtime-gamma\\bin\\javaw.exe', vendor: 'Mojang', version: '17.0.8', major: 17, arch: 'amd64', is64bit: true, source: 'managed' },
]

// ---- instances ----
function components(mc: string, loader?: { id: LoaderId; version: string }, client?: ClientId): InstanceComponent[] {
  const list: InstanceComponent[] = [{ uid: COMPONENT_MINECRAFT, version: mc, dependencyOnly: false }]
  if (loader && client) throw new Error(`the client ${client} cannot be combined with the mod loader ${loader.id}`)
  if (loader) list.push({ uid: LOADER_UIDS[loader.id], version: loader.version, dependencyOnly: false })
  if (client) {
    if (!settings.acceptedClientTerms.includes(client)) throw new Error('the terms of the client have not been accepted')
    list.push({ uid: CLIENT_UIDS[client], version: 'production', dependencyOnly: false })
  }
  return list
}
/** Minecraft versions LabyMod 4 supports (a slice of its real manifest). */
const clientVersions = ['26.3', '26.2', '26.1.2', '26.1', '1.21.11', '1.21.10', '1.21.8', '1.21.4', '1.20.6', '1.20.4', '1.20.1', '1.19.4', '1.18.2', '1.16.5', '1.12.2', '1.8.9']
const newInstance = (fields: Pick<Instance, 'id' | 'name' | 'icon' | 'components'> & Partial<Instance>): Instance => ({
  group: null, created: new Date().toISOString(), lastPlayed: null, playtime: { totalSecs: 0, lastSecs: 0 },
  managedPack: null, notes: '', sharedFolders: [...settings.sharedFoldersDefault], settings: {}, ...fields,
})
const instances: Instance[] = [
  newInstance({ id: 'inst-1', name: 'Vanilla 1.21.4', icon: 'grass', components: components('1.21.4'), created: daysAgo(90), lastPlayed: daysAgo(1),
    playtime: { totalSecs: 86_400 * 1.5, lastSecs: 5400 } }),
  newInstance({ id: 'inst-2', name: 'Fabric Optimized', icon: 'zap', group: 'Выживание', components: components('1.21.1', { id: 'fabric', version: '0.16.10' }),
    created: daysAgo(60), lastPlayed: daysAgo(0.1), playtime: { totalSecs: 3600 * 74, lastSecs: 7200 }, notes: 'Sodium + Lithium + Iris',
    settings: { memory: { minMib: 1024, maxMib: 6144, auto: false } } }),
  newInstance({ id: 'inst-3', name: 'Create: Above and Beyond', icon: 'gem', group: 'Модпаки', components: components('1.20.1', { id: 'forge', version: '1.20.1-47.3.0' }),
    created: daysAgo(30), lastPlayed: daysAgo(6), playtime: { totalSecs: 3600 * 12, lastSecs: 1800 }, sharedFolders: [],
    managedPack: { platform: 'modrinth', projectId: 'create-aab', versionId: 'create-aab-v1', name: 'Create: Above and Beyond', versionName: '1.4.1' } }),
  newInstance({ id: 'inst-4', name: 'PvP 1.8.9', icon: 'sword', group: 'Выживание', components: components('1.8.9', { id: 'forge', version: '1.8.9-11.15.1.2318' }),
    created: daysAgo(200), playtime: { totalSecs: 3600 * 140, lastSecs: 900 }, lastPlayed: daysAgo(30) }),
  newInstance({ id: 'inst-5', name: 'Снапшоты', icon: 'ghost', components: components('25w06a'), created: daysAgo(5) }),
]
if (freshInstall) instances.length = 0
const findInstance = (id: unknown): Instance => {
  const inst = instances.find((i) => i.id === id)
  if (!inst) throw new Error(`Экземпляр не найден: ${String(id)}`)
  return inst
}

// ---- content catalog ----
type Seed = [slug: string, title: string, author: string, description: string, downloads: number, categories: string[]]
type CatalogKind = 'mod' | 'modpack' | 'resourcePack' | 'shaderPack' | 'dataPack'
const catalog: Record<CatalogKind, Seed[]> = {
  mod: [
    ['sodium', 'Sodium', 'jellysquid3', 'Современный движок рендеринга, сильно повышающий FPS.', 98_000_000, ['optimization']],
    ['lithium', 'Lithium', 'jellysquid3', 'Оптимизация игровой логики, тиков и ИИ мобов.', 61_000_000, ['optimization']],
    ['iris', 'Iris Shaders', 'coderbot', 'Поддержка шейдеров, совместимая с OptiFine.', 54_000_000, ['decoration', 'optimization']],
    ['fabric-api', 'Fabric API', 'modmuss50', 'Базовая библиотека хуков для модов Fabric.', 140_000_000, ['library']],
    ['jei', 'Just Enough Items', 'mezz', 'Просмотр рецептов и предметов.', 120_000_000, ['utility']],
    ['create', 'Create', 'simibubi', 'Механизмы, шестерни и автоматизация.', 45_000_000, ['technology']],
    ['xaeros-minimap', "Xaero's Minimap", 'xaero96', 'Миникарта с вейпоинтами.', 38_000_000, ['utility']],
    ['modmenu', 'Mod Menu', 'Prospector', 'Список установленных модов прямо в игре.', 70_000_000, ['utility']],
    ['ferrite-core', 'FerriteCore', 'malte0811', 'Снижает потребление памяти.', 52_000_000, ['optimization']],
    ['journeymap', 'JourneyMap', 'techbrew', 'Карта мира в реальном времени.', 33_000_000, ['utility']],
    ['appleskin', 'AppleSkin', 'squeek502', 'Показывает сытость и насыщение.', 29_000_000, ['utility']],
    ['sophisticated-backpacks', 'Sophisticated Backpacks', 'P3pp3rF1y', 'Рюкзаки с улучшениями.', 21_000_000, ['storage']],
  ],
  modpack: [
    ['create-aab', 'Create: Above and Beyond', 'Zeroth', 'Модпак вокруг Create с квестами и прогрессией.', 3_200_000, ['adventure']],
    ['fabulously-optimized', 'Fabulously Optimized', 'robotkoer', 'Набор оптимизаций для Fabric.', 9_500_000, ['optimization']],
    ['all-the-mods-9', 'All the Mods 9', 'ATMTeam', 'Большой модпак «всё включено».', 7_800_000, ['kitchen-sink']],
    ['better-mc', 'Better MC', 'LunaPixelStudios', 'Ванильное расширение с новыми биомами.', 4_100_000, ['adventure']],
    ['rlcraft', 'RLCraft', 'Shivaxi', 'Хардкорное выживание в жестком мире.', 6_000_000, ['hardcore']],
  ],
  resourcePack: [
    ['faithful-32x', 'Faithful 32x', 'Faithful Team', 'Классический стиль, вдвое выше разрешение.', 18_000_000, ['vanilla-like']],
    ['fresh-animations', 'Fresh Animations', 'FreshLX', 'Новые анимации мобов.', 12_000_000, ['entities']],
    ['bare-bones', 'Bare Bones', 'Cleanstone', 'Минималистичная палитра.', 9_000_000, ['simplistic']],
    ['stay-true', 'Stay True', 'Stay True Team', 'Ванильный стиль с мелкими улучшениями.', 5_000_000, ['vanilla-like']],
    ['xray-ultimate', 'Dokucraft', 'Docm77', 'Средневековая тема.', 3_000_000, ['themed']],
  ],
  shaderPack: [
    ['complementary-reimagined', 'Complementary Shaders - Reimagined', 'EminGT', 'Красивые и быстрые шейдеры.', 31_000_000, ['quality']],
    ['bsl', 'BSL Shaders', 'CaptTatsu', 'Реалистичное освещение и вода.', 27_000_000, ['realistic']],
    ['photon', 'Photon', 'sixthsurge', 'Современные шейдеры для Iris.', 3_000_000, ['quality']],
    ['miniature', 'Miniature Shader', 'Atomix', 'Лёгкий пиксельный стиль.', 1_800_000, ['low-end']],
  ],
  dataPack: [
    ['terralith', 'Terralith', 'Stardust Labs', 'Сотни новых биомов и ландшафтов для ванильной генерации.', 8_700_000, ['worldgen']],
    ['vanilla-tweaks', 'Vanilla Tweaks', 'Vanilla Tweaks', 'Небольшие улучшения игрового процесса.', 6_400_000, ['utility']],
    ['incendium', 'Incendium', 'Stardust Labs', 'Переработанный Незер с новыми структурами.', 3_900_000, ['worldgen', 'adventure']],
    ['armor-statues', 'Armor Statues', 'Rapha', 'Позы для стоек для брони.', 2_000_000, ['utility']],
  ],
}

function hitFor(platform: Platform, s: Seed): SearchHit {
  return {
    platform, projectId: `${platform === 'modrinth' ? 'mr' : 'cf'}-${s[0]}`, slug: s[0], title: s[1], author: s[2],
    description: s[3], iconUrl: null, downloads: platform === 'modrinth' ? s[4] : Math.round(s[4] * 0.8), categories: s[5],
  }
}

function contentFilterOptions(platform: Platform, kind: CatalogKind): ContentFilterOptions {
  const tags = [...new Set((catalog[kind] ?? []).flatMap((seed) => seed[5]))]
  const loaderLabels = kind === 'mod' || kind === 'modpack' ? ['Fabric', 'Forge', 'Quilt', 'NeoForge']
    : kind === 'shaderPack' && platform === 'modrinth' ? ['Iris', 'OptiFine'] : []
  return {
    categories: tags.map((tag, i) => ({ id: platform === 'modrinth' ? tag : String(i + 1), label: tag, group: 'categories', parentId: null })),
    loaders: loaderLabels.map((label) => ({ id: label.toLowerCase(), label })),
  }
}

function searchContent(q: SearchQuery): SearchPage {
  const needle = q.query.trim().toLowerCase()
  const options = contentFilterOptions(q.platform, q.kind as CatalogKind)
  const tags = (q.categories ?? []).map((id) => options.categories.find((category) => category.id === id)?.label)
  const all = (catalog[q.kind as CatalogKind] ?? [])
    .map((s) => hitFor(q.platform, s))
    .filter((h) => !needle || h.title.toLowerCase().includes(needle) || h.description.toLowerCase().includes(needle))
    .filter((h) => tags.every((tag) => tag && h.categories.includes(tag)))
  if (q.sort === 'name') all.sort((a, b) => a.title.localeCompare(b.title))
  else if (q.sort === 'downloads' || q.sort === 'popularity' || (!q.sort && !needle)) all.sort((a, b) => b.downloads - a.downloads)
  return { hits: all.slice(q.offset, q.offset + q.limit), offset: q.offset, totalHits: all.length }
}

function projectVersions(platform: Platform, projectId: string, filter: VersionFilter): ProjectVersion[] {
  const slug = projectId.replace(/^(mr|cf)-/, '')
  const versions: ProjectVersion[] = [
    ['1.4.2', ['1.21.4', '1.21.3'], 'release'], ['1.4.1', ['1.21.1'], 'release'], ['1.4.0-beta.2', ['1.21'], 'beta'],
    ['1.3.9', ['1.20.1', '1.20.4'], 'release'], ['1.3.0-alpha.1', ['1.19.4'], 'alpha'],
  ].map(([num, gv, releaseType], i) => {
    // CurseForge: the third version has third-party downloads disabled by the author
    const blocked = platform === 'curseForge' && i === 2
    const filename = `${slug}-${num as string}.jar`
    return {
      platform, id: `${projectId}-v${i}`, projectId, name: `${slug} ${num as string}`, versionNumber: num as string,
      releaseType: releaseType as ProjectVersion['releaseType'], gameVersions: gv as string[], loaders: (i === 1 ? ['forge'] : ['fabric', 'quilt']) as LoaderId[], published: daysAgo(10 + i * 45),
      dependencies: [],
      files: [{
        url: blocked ? null : `https://cdn.example/${filename}`,
        downloadPage: blocked ? `https://www.curseforge.com/minecraft/mc-mods/${slug}/files/${5_000_000 + i}` : null,
        filename, size: 1_200_000 + i * 90_000, hashes: { sha1: null, sha512: null }, primary: true,
      }],
    }
  })
  return versions.filter(
    (v) => (!filter.gameVersion || v.gameVersions.includes(filter.gameVersion)) && (!filter.loader || v.loaders.includes(filter.loader)),
  )
}

// ---- local resources ----
const localResources = new Map<string, LocalResource[]>()
function resourcesFor(instanceId: string, kind: LocalResourceKind): LocalResource[] {
  const key = `${instanceId}:${kind}`
  let list = localResources.get(key)
  if (!list) {
    const seeds = (catalog[kind as CatalogKind] ?? []).slice(0, instanceId === 'inst-2' || instanceId === 'inst-3' ? 7 : 2)
    list = seeds.map((s, i) => {
      const fileName = `${s[0]}-1.${i}.${i + 2}.${kind === 'mod' ? 'jar' : 'zip'}`
      return {
        fileName, enabled: i !== 3, size: 600_000 + i * 410_000, isDir: false, modified: new Date().toISOString(),
        metadata: { id: s[0], name: s[1], version: `1.${i}.${i + 2}`, authors: [s[2]], description: s[3], icon: null, loader: null },
        origin: i % 3 === 2 ? null : { name: s[1], filename: fileName, update: { modrinth: { 'mod-id': `mr-${s[0]}`, version: `mr-${s[0]}-v${i}` } } },
      }
    })
    localResources.set(key, list)
  }
  return list
}

// ---- worlds, screenshots, servers ----
const worldsByInstance = new Map<string, World[]>()
function worldsFor(instanceId: string): World[] {
  let list = worldsByInstance.get(instanceId)
  if (!list) {
    list = instanceId === 'inst-5' ? [] : [
      { dirName: 'New World', name: 'Новый мир', gameMode: 'survival', hardcore: false, versionName: '1.21.1', lastPlayed: daysAgo(1), seed: '-4172144997902289642', icon: null, size: 84_000_000 },
      { dirName: 'Creative Build', name: 'Creative Build', gameMode: 'creative', hardcore: false, versionName: '1.20.1', lastPlayed: daysAgo(14), seed: '8675309', icon: null, size: 210_000_000 },
      { dirName: 'Hardcore', name: 'Hardcore', gameMode: 'survival', hardcore: true, versionName: '1.19.4', lastPlayed: daysAgo(40), seed: null, icon: null, size: 52_000_000 },
      { dirName: 'broken-save', name: 'broken-save', gameMode: null, hardcore: null, versionName: null, lastPlayed: daysAgo(90), seed: null, icon: null, size: 1_200_000 },
    ]
    worldsByInstance.set(instanceId, list)
  }
  return list
}
const findWorld = (instanceId: string, dirName: unknown) => {
  const world = worldsFor(instanceId).find((w) => w.dirName === dirName)
  if (!world) throw new Error(`world ${String(dirName)} does not exist`)
  return world
}
const datapacks = new Map<string, LocalResource[]>()
function datapacksFor(instanceId: string, world: string): LocalResource[] {
  const key = `${instanceId}:${world}`
  let list = datapacks.get(key)
  if (!list) {
    list = catalog.dataPack.slice(0, 2).map((seed, i) => {
      const fileName = `${seed[0]}-1.${i}.zip`
      return {
        fileName, enabled: true, size: 300_000 + i * 2_000_000, isDir: false, modified: new Date().toISOString(),
        metadata: { id: seed[0], name: seed[1], version: `1.${i}`, authors: [seed[2]], description: seed[3], icon: null, loader: null },
        origin: i === 0 ? { name: seed[1], filename: fileName, update: { modrinth: { 'mod-id': `mr-${seed[0]}`, version: `mr-${seed[0]}-v${i}` } } } : null,
      }
    })
    datapacks.set(key, list)
  }
  return list
}
const uniqueName = (taken: string[], name: string) => {
  let candidate = name
  for (let n = 1; taken.includes(candidate); n++) candidate = `${name} (${n})`
  return candidate
}
const fileNameOf = (path: unknown, fallback: string) => String(path).split(/[\\/]/).pop() || fallback
/** The real backend refuses to edit saves and servers.dat under a running game. */
const notRunning = (instanceId: unknown) => {
  if ([...sessions.values()].some((s) => s.instanceId === instanceId && s.state !== 'stopped')) throw new Error('the instance is running; stop the game first')
}

const shotColors = ['#3b82f6', '#22c55e', '#f59e0b', '#ef4444', '#a855f7', '#14b8a6', '#ec4899', '#84cc16']
const screenshotsByInstance = new Map<string, Screenshot[]>()
function screenshotsFor(instanceId: string): Screenshot[] {
  let list = screenshotsByInstance.get(instanceId)
  if (!list) {
    list = instanceId === 'inst-5' ? [] : shotColors.map((color, i) => {
      const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="${color}"/><stop offset="1" stop-color="#0f172a"/></linearGradient></defs><rect width="640" height="360" fill="url(#g)"/><text x="24" y="52" font-family="monospace" font-size="28" fill="#fff">screenshot ${i + 1}</text></svg>`
      const stamp = new Date(Date.now() - i * 5_400_000)
      const two = (n: number) => String(n).padStart(2, '0')
      const fileName = `${stamp.getFullYear()}-${two(stamp.getMonth() + 1)}-${two(stamp.getDate())}_${two(stamp.getHours())}.${two(stamp.getMinutes())}.${two(stamp.getSeconds())}.png`
      return { fileName, path: `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`, size: 1_400_000 + i * 120_000, modified: stamp.getTime() }
    })
    screenshotsByInstance.set(instanceId, list)
  }
  return list
}

const optionsByInstance = new Map<string, GameOption[] | null>()
function optionsFor(instanceId: string): GameOption[] | null {
  if (!optionsByInstance.has(instanceId)) {
    const sample = 'version:4671\nao:true\nenableVsync:true\nfov:0.0\ngraphicsPreset:"fancy"\nfullscreen:false\ngamma:0.5\nguiScale:2\nmaxFps:120\nparticles:0\nrenderClouds:"true"\nrenderDistance:12\nsimulationDistance:10\nentityShadows:true\nbobView:true\nmouseSensitivity:0.5\nrawMouseInput:true\nautoJump:false\nsoundCategory_master:1.0\nsoundCategory_music:0.5\nlang:en_us\nkey_key.forward:key.keyboard.w\nkey_key.jump:key.keyboard.space\nresourcePacks:["vanilla"]'
    optionsByInstance.set(instanceId, instanceId === 'inst-5' ? null : sample.split('\n').map((line) => {
      const at = line.indexOf(':')
      return { key: line.slice(0, at), value: line.slice(at + 1) }
    }))
  }
  return optionsByInstance.get(instanceId) ?? null
}

const serversByInstance = new Map<string, Server[]>()
function serversFor(instanceId: string): Server[] {
  let list = serversByInstance.get(instanceId)
  if (!list) {
    list = [
      { name: 'Hypixel', address: 'mc.hypixel.net', resourcePack: 'prompt' },
      { name: 'Мой сервер', address: '192.168.1.20:25566', resourcePack: 'accept' },
      { name: 'Офлайн сервер', address: 'offline.example.com', resourcePack: 'decline' },
    ]
    serversByInstance.set(instanceId, list)
  }
  return list
}
const serverAt = (instanceId: unknown, index: unknown) => {
  const server = serversFor(instanceId as string)[index as number]
  if (!server) throw new Error(`server ${String(index)} does not exist`)
  return server
}
async function pingServer(address: string): Promise<ServerStatus> {
  await sleep(300 + (address.length % 5) * 250)
  if (address.includes('offline')) throw new Error(`${address} did not answer within 5 s`)
  const local = /^\d/.test(address)
  return {
    motd: local ? 'Приватный сервер друзей' : 'Hypixel Network [1.8-1.21]  SKYBLOCK 0.21',
    version: local ? 'Paper 1.21.1' : 'Hypixel',
    protocol: 767, online: local ? 3 : 41_837, max: local ? 20 : 200_000, latencyMs: local ? 4 : 63 + (address.length % 40), favicon: null,
  }
}

let dataDir = '%APPDATA%\\_k0t1k'

// ---- launching ----
// Every launch is a session of its own, like in the backend: any number may run per instance.
const KEPT_FINISHED_SESSIONS = 3
const sessions = new Map<SessionId, RunSession>()
const sessionLogs = new Map<SessionId, GameLogLine[]>()
const MOCK_CRASH_ARCHIVE = 'k0t1k.mock.crashArchive'
function mockCrashArchive(): import('./crashArchive').ArchivedCrash[] {
  try { return JSON.parse(localStorage.getItem(MOCK_CRASH_ARCHIVE) ?? '[]') }
  catch (error) { console.warn('Cannot read mock crash archive', error); return [] }
}
const killFlags = new Set<SessionId>()
/** Sessions that ended in a crash and were not dismissed yet; the mock crashes when the joined server starts with `crash`. */
const crashed = new Map<SessionId, CrashInfo>()
const launches = new Map<string, number>()
let nextSession = 1
const live = (sessionId: SessionId) => sessions.get(sessionId)?.state === 'running'
const setRun = (sessionId: SessionId, state: RunState, exitCode?: number) => {
  const session = sessions.get(sessionId)!
  session.state = state
  emit('instance-state', { sessionId, instanceId: session.instanceId, number: session.number, state, exitCode } satisfies InstanceRunState)
}
let logSeq = 0
const logBatch = (sessionId: SessionId, lines: Omit<GameLogLine, 'seq'>[]) => {
  const numbered = lines.map((l) => ({ ...l, seq: logSeq++ }))
  const kept = sessionLogs.get(sessionId)!
  kept.push(...numbered)
  kept.splice(0, Math.max(0, kept.length - 5000))
  emit('game-log', { sessionId, lines: numbered } satisfies GameLogBatch)
}
const log = (sessionId: SessionId, stream: GameLogLine['stream'], line: string) => logBatch(sessionId, [{ stream, line }])

/** A chatty modpack: 20k lines in batches, to exercise the log cap and batching. */
async function logFlood(sessionId: SessionId) {
  const total = 20_000
  const batch = 400
  for (let n = 0; n < total && !killFlags.has(sessionId); n += batch) {
    logBatch(sessionId, Array.from({ length: batch }, (_, i) => ({
      stream: 'stdout' as const,
      line: `[Worker-Main-${i % 8}/INFO]: Loaded recipe #${n + i} of ${total}`,
    })))
    await sleep(8)
  }
}

/** Ends a session the way the backend does: `stopped` event, then the oldest finished logs of the instance go. */
function finish(sessionId: SessionId, exitCode: number) {
  const session = sessions.get(sessionId)!
  const inst = findInstance(session.instanceId)
  inst.lastPlayed = new Date().toISOString()
  inst.playtime = { totalSecs: inst.playtime.totalSecs + 120, lastSecs: 120 }
  log(sessionId, 'launcher', `Процесс игры завершён с кодом ${exitCode}`)
  setRun(sessionId, 'stopped', exitCode)
  const finished = [...sessions.values()].filter((s) => s.instanceId === session.instanceId && s.state === 'stopped')
  for (const old of finished.slice(0, Math.max(0, finished.length - KEPT_FINISHED_SESSIONS))) {
    sessions.delete(old.sessionId)
    sessionLogs.delete(old.sessionId)
  }
}

function launch(instanceId: string, server?: string): SessionId {
  const inst = findInstance(instanceId)
  const joined = server ?? inst.joinServer ?? ''
  const sessionId = nextSession++
  const number = (launches.get(instanceId) ?? 0) + 1
  launches.set(instanceId, number)
  sessions.set(sessionId, { sessionId, instanceId, number, state: 'preparing', startedAt: new Date().toISOString() })
  sessionLogs.set(sessionId, [])
  setRun(sessionId, 'preparing')
  log(sessionId, 'launcher', `Запуск ${inst.name}...`)
  if (joined) log(sessionId, 'launcher', `Подключение к серверу ${joined}`)
  void (async () => {
    await fakeTask(`launch-${sessionId}`, `Подготовка ${inst.name}`, ['Метаданные', 'Библиотеки', 'Ассеты', 'Java'], 400)
    if (killFlags.has(sessionId)) return
    setRun(sessionId, 'running')
    const tag = () => new Date().toTimeString().slice(0, 8)
    const lines: [GameLogLine['stream'], string][] = [
      ['stdout', `[${tag()}] [main/INFO]: Loading Minecraft ${inst.components[0]?.version ?? ''}`],
      ['stdout', `[${tag()}] [main/INFO]: Setting user: ${settings.accounts[0]?.name ?? 'Player'}`],
      ['stdout', `[${tag()}] [Render thread/INFO]: Backend library: LWJGL version 3.3.3`],
      ['stdout', `[${tag()}] [main/WARN]: Ambiguity between arguments [--version] and [--gameDir]`],
      ['stdout', `[${tag()}] [Worker-Main-1/INFO]: Reloading ResourceManager`],
      ['stderr', `[${tag()}] [Render thread/ERROR]: Failed to load sound event minecraft:ambient.cave`],
      ['stdout', `[${tag()}] [Server thread/DEBUG]: Preparing spawn area: 72%`],
      ['stdout', `[${tag()}] [Server thread/INFO]: Done (3.412s)! For help, type "help"`],
    ]
    for (const [stream, line] of lines) {
      if (killFlags.has(sessionId)) return
      log(sessionId, stream, line)
      await sleep(500)
    }
    if (joined.startsWith('crash')) {
      await sleep(800)
      log(sessionId, 'stderr', '# A fatal error has been detected by the Java Runtime Environment')
      const archiveId = crypto.randomUUID()
      const info: CrashInfo = { exitCode: 1, crashReport: 'C:\\mock\\crash-reports\\crash-2026-01-01_12.00.00-client.txt', archiveId }
      const saved: import('./crashArchive').ArchivedCrash = {
        id: archiveId, instanceId, instanceName: inst.name, sessionId, source: 'live', hasProvenLog: true, startedAt: sessions.get(sessionId)!.startedAt,
        exitCode: 1, hasCrashReport: true, logTruncated: false, reportTruncated: false,
        log: (sessionLogs.get(sessionId) ?? []).map(line => line.line).join('\n'),
        crashReport: 'Mock crash report: a fatal error has been detected.',
      }
      localStorage.setItem(MOCK_CRASH_ARCHIVE, JSON.stringify([...mockCrashArchive(), saved]))
      crashed.set(sessionId, info)
      finish(sessionId, 1)
      emit('game-crashed', { sessionId, instanceId, ...info } satisfies GameCrashed)
      return
    }
    if (instanceId === 'inst-3') void logFlood(sessionId)
    let n = 0
    while (!killFlags.has(sessionId) && live(sessionId)) {
      log(sessionId, 'stdout', `[${tag()}] [Server thread/INFO]: Autosave tick ${++n}`)
      await sleep(2500)
    }
  })()
  return sessionId
}

async function killSession(sessionId: SessionId) {
  const session = sessions.get(sessionId)
  if (!session || session.state === 'stopped') throw new Error('the session is not running')
  killFlags.add(sessionId)
  setRun(sessionId, 'stopping')
  await sleep(600)
  finish(sessionId, 0)
}

async function killInstance(instanceId: string) {
  const liveSessions = [...sessions.values()].filter((s) => s.instanceId === instanceId && s.state !== 'stopped')
  if (!liveSessions.length) throw new Error('the instance is not running')
  await Promise.all(liveSessions.map((s) => killSession(s.sessionId)))
}

// ---- transfer ----
const blockedPolls = new Map<string, number>()
const exportTree: Record<string, [name: string, size: number | null][]> = {
  '': [['mods', null], ['config', null], ['resourcepacks', null], ['saves', null], ['logs', null], ['crash-reports', null], ['options.txt', 1_200], ['servers.dat', 480]],
  config: [['sodium-options.json', 900], ['iris.properties', 300], ['create-common.toml', 18_000]],
  saves: [['New World', null], ['Creative Build', null]],
  logs: [['latest.log', 240_000], ['2026-01-01-1.log.gz', 31_000]],
  'crash-reports': [['crash-2026-01-01.txt', 12_000]],
  resourcepacks: [['faithful-32x.zip', 18_000_000]],
}
function exportEntries(inst: Instance, dir: string): ExportEntry[] {
  const rows = dir === 'mods' ? resourcesFor(inst.id, 'mod').map((r): [string, number | null] => [r.fileName, r.size]) : (exportTree[dir] ?? [])
  const excluded = ['logs', 'crash-reports']
  return rows
    .map(([name, size]): ExportEntry => {
      const path = dir ? `${dir}/${name}` : name
      return {
        name, path, size, isDir: size === null,
        linked: !dir && inst.sharedFolders.includes(name as Instance['sharedFolders'][number]),
        defaultExcluded: excluded.includes(path),
      }
    })
    .sort((x, y) => Number(y.isDir) - Number(x.isDir) || x.name.localeCompare(y.name))
}

let aiSettings: Omit<AiSettings, 'destination'> = { provider: 'ollama', endpoint: 'http://127.0.0.1:11434/api/chat', model: '', hasKey: false, keyHint: null, configured: false, openaiConnected: false }
const aiDestination = () => aiSettings.provider === 'ollama' && /(?:[:\-]cloud)$/.test(aiSettings.model) ? 'https://ollama.com/api/chat' : aiSettings.endpoint
const aiSettingsView = (): AiSettings => clone({ ...aiSettings, destination: aiDestination() })
let aiOpenaiAttempt = 0
let ollamaCloudConnected = false
const aiBinding = (provider: AiProvider, endpoint: string) => provider === 'gemini'
  ? endpoint.replace(/\/models\/[^/]+:generateContent$/, '/models/{model}:generateContent') : endpoint

// Chat mock data is separate from real launcher data and survives browser reloads.
type MockSession = Omit<ChatSession, 'sourceAvailable'> & { process: string | null }
const chatKey = 'k0t1k.mock.chat-sessions.v1'
const chatProcess = crypto.randomUUID()
let mockActiveWorkshopSession: string | null = null
const chatRecords = (): MockSession[] => {
  const raw = localStorage.getItem(chatKey)
  if (raw === null) return []
  const parsed: unknown = JSON.parse(raw)
  if (!Array.isArray(parsed)) throw new Error('Corrupt mock chat sessions')
  return parsed as MockSession[]
}
const validChatSource = (source: unknown, live: boolean) => typeof source === 'string' && (/^archive:[a-zA-Z0-9_-]{1,80}$/.test(source) || (live && /^live:(0|[1-9][0-9]*)$/.test(source) && BigInt(source.slice(5)) <= 18446744073709551615n))
const chatView = (record: MockSession): ChatSession => {
  const { process, ...session } = record
  return clone({ ...session, sourceAvailable: !session.source?.startsWith('live:') || process === chatProcess })
}
const chatWrite = (records: MockSession[]) => localStorage.setItem(chatKey, JSON.stringify(records))
const checkChat = (record: MockSession) => {
  if (new TextEncoder().encode(record.title).length > 512 || new TextEncoder().encode(record.data.draft).length > 1024 * 1024) throw new Error('Chat title or draft is too large')
  if ((record.kind === 'workshop' && (record.source !== null || record.data.messages.length !== 0)) || (record.kind === 'crash' && !validChatSource(record.source, true))) throw new Error('Invalid chat session kind, source or workshop messages')
  if (record.data.attachmentSource !== null && !validChatSource(record.data.attachmentSource, false)) throw new Error('Attachment source must be a stable archive source')
  for (const turn of record.data.messages) for (const item of turn.attachments ?? []) {
    if (!item.name || new TextEncoder().encode(item.name).length > 512 || /[\/\\:\u0000-\u001f\u007f]/.test(item.name)) throw new Error('Invalid attachment name')
  }
  if (new TextEncoder().encode(JSON.stringify(record)).length > 16 * 1024 * 1024) throw new Error('Chat session exceeds 16 MiB; start a new chat to continue')
}

// ---- command table ----
async function invoke(cmd: string, input: Args | Uint8Array = {}, headers?: Record<string, string>): Promise<unknown> {
  await sleep(60)
  const a: Args = input instanceof Uint8Array ? {} : input
  switch (cmd) {
    case 'chat_session_list': {
      const sessions: Pick<ChatSession, 'id' | 'kind' | 'source' | 'title' | 'updatedAt'>[] = []
      const errors: string[] = []
      for (const record of chatRecords()) {
        try {
          if (!record || typeof record.id !== 'string' || typeof record.title !== 'string' || typeof record.updatedAt !== 'string' || !Number.isFinite(Date.parse(record.updatedAt)) || !['workshop', 'crash'].includes(record.kind)) throw new Error('Invalid session header')
          checkChat(record)
          const { id, kind, source, title, updatedAt } = record
          sessions.push({ id, kind, source, title, updatedAt })
        } catch (error) { errors.push(`Chat session ${record?.id ?? '?'}: ${String(error)}`) }
      }
      sessions.sort((a, b) => b.updatedAt.localeCompare(a.updatedAt))
      return { sessions, errors }
    }
    case 'chat_session_create': {
      const kind = a.kind as MockSession['kind']
      if (kind !== 'workshop' && kind !== 'crash') throw new Error('Invalid chat session kind')
      const source = a.source as string | null
      const record: MockSession = { id: crypto.randomUUID(), kind, source, title: a.title as string, updatedAt: new Date().toISOString(), revision: 0, process: source?.startsWith('live:') ? chatProcess : null, data: { draft: '', messages: [], selected: null, attachmentSource: null, target: null } }
      checkChat(record)
      const records = chatRecords(); records.push(record); chatWrite(records)
      return chatView(record)
    }
    case 'chat_session_load': {
      const record = chatRecords().find((r) => r.id === a.id)
      if (!record) throw new Error('Chat session not found')
      return chatView(record)
    }
    case 'chat_session_save': {
      const records = chatRecords(); const index = records.findIndex((r) => r.id === a.id)
      if (index < 0) throw new Error('Chat session not found')
      const previous = records[index]!
      if (previous.revision !== a.revision) throw new Error('Chat session changed; reload before saving')
      const record = { ...previous, revision: previous.revision + 1, data: clone(a.data as SessionData), title: a.title as string, updatedAt: new Date().toISOString() }
      checkChat(record); records[index] = record; chatWrite(records)
      return chatView(record)
    }
    case 'java_workshop_activate': {
      const id = a.sessionId as string | null
      if (id !== null && !chatRecords().some((r) => r.id === id && r.kind === 'workshop')) throw new Error('Workshop session not found')
      mockActiveWorkshopSession = id
      return null
    }
    case 'chat_session_remove': {
      if (mockActiveWorkshopSession === a.id) throw new Error('Deactivate the workshop session before deleting it')
      const records = chatRecords(); const index = records.findIndex((r) => r.id === a.id)
      if (index < 0) throw new Error('Chat session not found')
      if (records[index]!.revision !== a.revision) throw new Error('Chat session changed; reload before deleting')
      records.splice(index, 1); chatWrite(records); return undefined
    }
    case 'get_ai_settings': return aiSettingsView()
    case 'list_ai_models': {
      if (aiSettings.provider !== 'ollama' && !aiSettings.hasKey && !aiSettings.openaiConnected) throw new Error('AI credentials are not configured')
      const models = {
        ollama: [{ id: 'mock-local', displayName: 'Local model' }],
        openAiCompatible: [{ id: 'mock-openai', displayName: 'OpenAI model' }],
        claude: [{ id: 'mock-claude', displayName: 'Claude model' }],
        gemini: [{ id: 'gemini-mock', displayName: 'Gemini model' }],
        groq: [{ id: 'groq-mock', displayName: 'Groq model' }],
      }
      return clone(models[aiSettings.provider])
    }
    case 'save_ai_settings': {
      const next = a.settings as Pick<AiSettings, 'provider' | 'endpoint' | 'model'>
      const sameBinding = next.provider === aiSettings.provider && aiBinding(next.provider, next.endpoint) === aiBinding(aiSettings.provider, aiSettings.endpoint)
      const hasKey = typeof a.apiKey === 'string' ? a.apiKey.length > 0 : sameBinding && aiSettings.hasKey
      const openaiConnected = sameBinding && !hasKey && aiSettings.openaiConnected
      const keyHint = !hasKey ? null : typeof a.apiKey === 'string' ? `••••${a.apiKey.slice(-4)}` : aiSettings.keyHint
      if (!sameBinding || hasKey) aiOpenaiAttempt++
      aiSettings = { ...next, hasKey, keyHint, openaiConnected, configured: !!next.model.trim() && (next.provider === 'ollama' || hasKey || openaiConnected) }
      return aiSettingsView()
    }
    case 'ai_openai_login': {
      if (aiSettings.provider !== 'openAiCompatible') throw new Error('Choose OpenAI first')
      const attempt = ++aiOpenaiAttempt
      await sleep(400)
      if (attempt !== aiOpenaiAttempt) throw new Error('OpenAI sign-in cancelled')
      aiSettings = { ...aiSettings, endpoint: 'https://api.openai.com/v1/responses', hasKey: false, openaiConnected: true, configured: !!aiSettings.model.trim() }
      return aiSettingsView()
    }
    case 'cancel_ai_openai_login': aiOpenaiAttempt++; return undefined
    case 'disconnect_ai_openai':
      aiOpenaiAttempt++
      aiSettings = { ...aiSettings, endpoint: 'https://api.openai.com/v1/chat/completions', openaiConnected: false, configured: !!aiSettings.model.trim() && aiSettings.hasKey }
      return aiSettingsView()
    case 'ai_ollama_cloud_status': return ollamaCloudConnected
    case 'ai_ollama_cloud_login':
      ollamaCloudConnected = true
      return undefined
    case 'list_ai_ollama_cloud_models':
      if (!ollamaCloudConnected) throw new Error('Sign in to Ollama first')
      return [{ id: 'mock-remote:cloud', displayName: 'Cloud model' }]
    case 'ai_test_connection':
      if (!aiSettings.configured) throw new Error('AI is not configured')
      return undefined
    case 'import_existing_crashes': return { imported: 0, skipped: 0, errors: [] }
    case 'list_crash_archive': return mockCrashArchive().map(({ log: _log, crashReport: _report, ...entry }) => entry)
    case 'get_crash_archive': {
      const item = mockCrashArchive().find(entry => entry.id === a.id)
      if (!item) throw new Error('Crash not found')
      return clone(item)
    }
    case 'prepare_crash_chat': {
      const source = String(a.source)
      const archiveId = /^archive:[A-Za-z0-9_-]{1,80}$/.test(source) ? source.slice(8) : undefined
      const sessionId = /^live:(0|[1-9]\d*)$/.test(source) ? Number(source.slice(5)) : undefined
      if (archiveId === undefined && (sessionId === undefined || !Number.isSafeInteger(sessionId))) throw new Error('Invalid crash source')
      const item = mockCrashArchive().find(entry => archiveId !== undefined ? entry.id === archiveId : entry.sessionId === sessionId)
      const files: import('./crashChat').CrashFile[] = []
      if (item?.crashReport) files.push({ kind: 'report', source, name: 'crash-report.txt', text: item.crashReport, truncated: item.reportTruncated })
      if (item?.log && (item.source === 'live' || item.hasProvenLog || (!item.source && item.sessionId != null))) files.push({ kind: 'log', source, name: 'session.log', text: item.log, truncated: item.logTruncated })
      if (!item && sessionId !== undefined && crashed.has(sessionId)) {
        const text = (sessionLogs.get(sessionId) ?? []).map(line => line.line).join('\n')
        if (text) files.push({ kind: 'log', source, name: 'session.log', text, truncated: false })
      } else if (!item) throw new Error('Crash not found')
      const exitStatus = item?.exitCode != null ? String(item.exitCode) : item?.source === 'imported' ? 'unknown' : 'signal'
      return { source, exitStatus, files } satisfies import('./crashChat').CrashChatPreview
    }
    case 'send_crash_chat': {
      if (!aiSettings.configured || a.destination !== aiDestination() || a.model !== aiSettings.model) throw new Error('AI settings changed')
      const source = String(a.source)
      if (!/^archive:[A-Za-z0-9_-]{1,80}$/.test(source) && !/^live:(0|[1-9]\d*)$/.test(source)) throw new Error('Invalid crash source')
      const files = a.files as import('./crashChat').CrashFile[]
      if (!Array.isArray(files) || files.length > 2) throw new Error('Invalid crash attachments')
      if (files.length) {
        const preview = await invoke('prepare_crash_chat', { source }) as import('./crashChat').CrashChatPreview
        const kinds = new Set<string>()
        for (const file of files) {
          if (kinds.has(file.kind) || !preview.files.some(expected => expected.kind === file.kind && expected.source === file.source && expected.name === file.name && expected.text === file.text && expected.truncated === file.truncated)) throw new Error('Crash attachments changed')
          kinds.add(file.kind)
        }
      }
      return a.language === 'ru' ? 'Пример анализа: проверьте журнал и установленные моды.' : 'Example diagnosis: check the log and installed mods.'
    }
    case 'plan_ai_modpack':
      if (!aiSettings.configured || a.destination !== aiDestination() || a.model !== aiSettings.model) throw new Error('AI settings changed')
      return { mods: [{ projectId: 'mr-sodium', title: 'Sodium', slug: 'sodium', versionId: 'mr-sodium-v0', versionName: '1.4.2' }], unavailable: ['Example unavailable mod'] }
    case 'ai_catalog_query':
      if (!aiSettings.configured || a.destination !== aiDestination() || a.model !== aiSettings.model) throw new Error('AI settings changed')
      return a.kind === 'modpack' ? 'All the Mods' : 'Sodium'
    case 'list_instances': return clone({ instances, errors: [] })
    case 'create_instance': {
      const r = a.request as CreateInstanceRequest
      const inst = newInstance({ id: nextId('inst'), name: r.name, icon: r.icon, group: r.group || null, components: components(r.minecraftVersion, r.loader, r.client) })
      await fakeTask(`create-${inst.id}`, `Создание ${inst.name}`, ['Метаданные Minecraft', 'Метаданные загрузчика', 'Подготовка папки'], 300)
      instances.push(inst)
      return clone(inst)
    }
    case 'rename_instance': { const i = findInstance(a.instanceId); i.name = a.name as string; return clone(i) }
    case 'delete_instance':
      if ([...sessions.values()].some((s) => s.instanceId === a.instanceId && s.state !== 'stopped')) {
        throw new Error('the instance is running; stop all its sessions before deleting')
      }
      instances.splice(instances.indexOf(findInstance(a.instanceId)), 1); return undefined
    case 'copy_instance': {
      const src = findInstance(a.instanceId)
      const copy: Instance = { ...clone(src), id: nextId('inst'), name: a.name as string, created: new Date().toISOString(), lastPlayed: null, playtime: { totalSecs: 0, lastSecs: 0 } }
      instances.push(copy)
      return clone(copy)
    }
    case 'create_migration_copy': {
      const src = findInstance(a.instanceId)
      if ([...sessions.values()].some(s => s.instanceId === src.id && s.state !== 'stopped')) throw new Error('the instance is running; stop it before migration')
      const copy: Instance = { ...clone(src), id: nextId('inst'), name: a.name as string, created: new Date().toISOString(), lastPlayed: null, playtime: { totalSecs: 0, lastSecs: 0 }, sharedFolders: [], managedPack: null, components: components(a.minecraftVersion as string, a.loader as CreateInstanceRequest['loader']) }
      instances.push(copy)
      return clone(copy)
    }
    case 'set_instance_group': { const i = findInstance(a.instanceId); i.group = (a.group as string | null) || null; return clone(i) }
    case 'update_instance_settings': {
      const i = findInstance(a.instanceId)
      const { icon, notes, sharedFolders, settings: groups } = clone(a.settings as InstanceSettingsUpdate)
      Object.assign(i, { icon, notes, sharedFolders, joinServer: (a.settings as InstanceSettingsUpdate).joinServer || null, settings: groups })
      return clone(i)
    }
    case 'change_instance_versions': {
      const i = findInstance(a.instanceId)
      if ([...sessions.values()].some((s) => s.instanceId === i.id && s.state !== 'stopped')) {
        throw new Error('the instance is running; stop it before changing its versions')
      }
      await fakeTask(`game:${i.id}`, `Загрузка игры: ${i.name}`, ['Библиотеки', 'Ассеты'], 300)
      i.components = components(a.minecraftVersion as string, (a.loader as CreateInstanceRequest['loader']) ?? undefined, (a.client as ClientId | undefined) ?? undefined)
      return clone(i)
    }
    case 'set_component_disabled': {
      const i = findInstance(a.instanceId)
      const c = i.components.find((c) => c.uid === a.uid)
      if (!c) throw new Error('the instance has no such component')
      c.disabled = a.disabled as boolean
      return clone(i)
    }
    case 'get_instances_dir': return 'C:\\mock\\instances'
    case 'set_instance_icon': { const i = findInstance(a.instanceId); i.icon = `custom:icon-${Date.now()}.png`; return clone(i) }
    case 'reset_instance_icon': { const i = findInstance(a.instanceId); i.icon = 'default'; return clone(i) }
    case 'open_instance_folder': return undefined
    case 'launch_instance': return launch(a.instanceId as string, (a.server as string | undefined) || undefined)
    case 'kill_session': await killSession(a.sessionId as SessionId); return undefined
    case 'kill_instance': await killInstance(a.instanceId as string); return undefined
    case 'list_run_states': return clone([...sessions.values()].map((s) => ({ ...s, crash: crashed.get(s.sessionId) })))
    case 'dismiss_crash': crashed.delete(a.sessionId as SessionId); return undefined
    case 'upload_game_log': {
      await sleep(500)
      return { id: 'mock', url: 'https://mclo.gs/mock', raw: 'https://api.mclo.gs/1/raw/mock' } satisfies UploadedLog
    }
    case 'get_game_logs': return clone(sessionLogs.get(a.sessionId as SessionId) ?? [])
    case 'list_minecraft_versions': return minecraftVersions
    case 'list_loader_versions': { await sleep(250); return loaderVersions(a.minecraftVersion as string, a.loader as LoaderId) }
    case 'list_client_versions': await sleep(200); return [...clientVersions]
    case 'get_client_terms':
      await sleep(200)
      return { text: 'LabyMod Terms of Service\n\n1. By using LabyMod you agree to these terms.\n2. (Mock text: the real one is downloaded from dl.labymod.net.)', accepted: settings.acceptedClientTerms.includes(a.client as string) }
    case 'accept_client_terms':
      if (!settings.acceptedClientTerms.includes(a.client as string)) settings.acceptedClientTerms.push(a.client as string)
      persistSettings()
      return undefined
    case 'detect_java': await sleep(400); return javaInstalls
    case 'list_managed_java': return managedJava
    case 'list_managed_java_usage':
      return managedJava.map((j): ManagedJavaUsage => ({
        path: j.path, dir: j.path.replace(/\\bin\\javaw\.exe$/, ''), major: j.major, running: false,
        usedBy: instances.filter((i) => (j.major === 21) === /^1\.(2[1-9]|20\.[5-9])/.test(i.components[0]!.version) && j.major !== 17).map((i) => i.id),
      }))
    case 'delete_managed_java': {
      const at = managedJava.findIndex((j) => j.path.startsWith(a.dir as string))
      if (at >= 0) managedJava.splice(at, 1)
      return undefined
    }
    case 'get_settings': return clone(settings)
    case 'proxy_auth_status': return { supported: false, configured: false }
    case 'save_settings': {
      // Like the backend, the onboarding record belongs to its own commands
      const { onboarding } = settings
      const next = a.settings as GlobalSettings
      if (next.proxy.endpoint.includes('@')) throw new Error('Proxy credentials are not supported')
      settings = { ...clone(next), onboarding }
      persistSettings()
      return undefined
    }
    case 'mark_onboarding': {
      const flag = { welcome: 'welcomeDone', checklist: 'checklistHidden', instanceTour: 'instanceTourDone' } as const
      settings.onboarding[flag[a.step as keyof typeof flag]] = true
      persistSettings()
      return undefined
    }
    case 'get_system_info':
      return { totalRamMib: 16_384, os: 'Windows 11 (мок)', appVersion: '0.1.0', dataDir, portable: false, exeDir: 'C:\\Program Files\\_k0t1k' } satisfies SystemInfo
    // `?update=available|error|blocked|none|delayed` previews the update states
    case 'check_for_update': {
      await sleep(500)
      const mode = new URLSearchParams(location.search).get('update')
      if (mode === 'error') throw new Error('mock: The update could not be verified or downloaded. Details are in launcher.log.')
      const base = { currentVersion: '0.1.0', delayed: mode === 'delayed', installBlocked: mode === 'blocked' ? 'This is a development build, it cannot replace itself' : null }
      if (mode === 'none' || mode === 'delayed') return { ...base, status: 'unavailable' } satisfies UpdateStatus
      if (mode === null) return { ...base, status: 'upToDate' } satisfies UpdateStatus
      return { ...base, status: 'available', release: { version: '0.2.0', notesUrl: 'https://github.com/hhhhhffd/_k0t1k/releases/tag/v0.2.0' } } satisfies UpdateStatus
    }
    case 'note_update_activity': return undefined
    case 'install_update': await sleep(1500); throw new Error('mock: restart is not available in the browser')
    case 'set_data_dir': dataDir = (a.path as string | null) ?? '%APPDATA%\\_k0t1k'; return true
    case 'open_data_dir': return undefined
    case 'open_launcher_folder': return undefined
    case 'list_icon_library': return []
    case 'list_cat_packs': return [] satisfies CatPack[]
    case 'list_icon_sets': return [] satisfies IconSet[]
    case 'list_system_fonts': return ['Arial', 'Bahnschrift', 'Calibri', 'Cambria', 'Candara', 'Cascadia Code', 'Comic Sans MS', 'Consolas', 'Constantia', 'Corbel', 'Courier New', 'Segoe Print', 'Franklin Gothic Medium', 'Gabriola', 'Georgia', 'Impact', 'Inter', 'Lucida Console', 'Microsoft YaHei', 'Palatino Linotype', 'Roboto', 'Segoe UI', 'Segoe UI Variable', 'Sitka', 'Tahoma', 'Times New Roman', 'Trebuchet MS', 'Verdana', 'Yu Gothic', 'DejaVu Sans'] satisfies string[]
    case 'list_theme_files': return { themes: [], errors: [] } satisfies ThemeFiles
    // `?onboarding` in the URL previews the first-run screen (`?onboarding=temp` for the zip variant)
    case 'get_onboarding': {
      const reason = new URLSearchParams(location.search).get('onboarding')
      return reason === null ? null : ({ reason: reason === 'temp' ? 'temp' : 'folder', exeDir: 'C:\\Users\\user\\Desktop', defaultTarget: 'C:\\Users\\user\\AppData\\Local\\Programs\\_k0t1k' } satisfies OnboardingInfo)
    }
    case 'relocate': case 'keep_portable_here': await sleep(600); return undefined
    case 'get_relocation_report': return null
    case 'create_shortcuts': return ['C:\\Users\\user\\Desktop\\_k0t1k.lnk']
    case 'get_uninstall_plan': return { folders: [dataDir], shortcuts: ['C:\\Users\\user\\Desktop\\_k0t1k.lnk'] } satisfies UninstallPlan
    case 'uninstall': return undefined
    case 'open_shared_folder': return undefined
    case 'add_offline_account': {
      const acc: Account = { id: nextId('acc'), name: a.name as string, kind: 'offline' }
      settings.accounts.push(acc)
      settings.selectedAccountId ??= acc.id
      persistSettings()
      return acc
    }
    case 'start_microsoft_login':
      mockLoginCancelled = false
      return { userCode: 'MOCK1234', verificationUri: 'https://www.microsoft.com/link', expiresIn: 900 } satisfies DeviceCodeInfo
    case 'finish_microsoft_login': {
      emit('microsoft-login-stage', 'waiting' satisfies LoginStage)
      for (let i = 0; i < 40 && !mockLoginCancelled; i++) await sleep(100)
      // Stage delays are long enough to look at; `?mockLoginFail=<stage>` makes that step fail.
      const failAt = new URLSearchParams(location.search).get('mockLoginFail')
      for (const stage of ['microsoft', 'xbox', 'minecraft', 'profile'] as const) {
        if (mockLoginCancelled) break
        emit('microsoft-login-stage', stage)
        await sleep(1200)
        if (failAt === stage) throw 'Xbox Live (XSTS) вернул ошибку 503'
      }
      if (mockLoginCancelled) throw 'вход через Microsoft отменён'
      emit('microsoft-login-stage', 'done' satisfies LoginStage)
      return mockPremiumAccount('microsoft', 'MockSteve')
    }
    case 'cancel_microsoft_login': mockLoginCancelled = true; return undefined
    case 'begin_elyby_login': {
      if (elybyAttempt) throw new Error('An ely.by sign-in is already in progress')
      elybyAttempt = { id: ++nextElybyAttempt, running: false }
      return elybyAttempt.id
    }
    case 'cancel_elyby_login': {
      if (!elybyAttempt || elybyAttempt.id !== a.attemptId) return false
      elybyAttempt = null
      return true
    }
    case 'elyby_login': {
      const attempt = elybyAttempt
      if (!attempt || attempt.id !== a.attemptId || attempt.running) throw new Error('No matching ely.by attempt')
      attempt.running = true
      await sleep(400)
      if (elybyAttempt !== attempt) throw new Error('ely.by sign-in was cancelled')
      if (a.password !== 'wrong' && (a.username as string).includes('2fa') && !a.totp) {
        attempt.running = false
        return { account: null, twoFactorRequired: true } satisfies ElybyLoginResult
      }
      elybyAttempt = null
      if (a.password === 'wrong') throw 'Неверный логин или пароль ely.by'
      return { account: mockPremiumAccount('elyby', (a.username as string).split('@')[0]), twoFactorRequired: false } satisfies ElybyLoginResult
    }
    case 'export_account':
      if ((a.password as string).length < 10) throw 'The password must be at least 10 characters'
      return undefined
    case 'import_account': {
      await sleep(400)
      if (a.password === 'wrong') throw 'Wrong password or the file is damaged'
      const existing = settings.accounts.find((x) => x.id === 'ms-mocksteve')
      if (existing && !a.overwrite) return { account: existing, alreadyExists: true } satisfies AccountImportResult
      return { account: mockPremiumAccount('microsoft', 'MockSteve'), alreadyExists: false } satisfies AccountImportResult
    }
    case 'remove_account':
      settings.accounts = settings.accounts.filter((x) => x.id !== a.accountId)
      if (settings.selectedAccountId === a.accountId) settings.selectedAccountId = settings.accounts[0]?.id ?? null
      persistSettings()
      return undefined
    case 'select_account': settings.selectedAccountId = a.accountId as string; persistSettings(); return undefined
    case 'list_content_filters': return contentFilterOptions(a.platform as Platform, a.kind as CatalogKind)
    case 'search_content': await sleep(250); return searchContent(a.query as SearchQuery)
    case 'get_project': {
      await sleep(250)
      const platform = a.platform as Platform
      const hit = Object.values(catalog).flat().map((seed) => hitFor(platform, seed)).find((item) => item.projectId === a.projectId)
      if (!hit) throw new Error('Project not found')
      return { platform, id: hit.projectId, slug: hit.slug, title: hit.title, description: hit.description, body: hit.description, gallery: [], iconUrl: hit.iconUrl, kind: null, side: null, authors: [hit.author], categories: hit.categories, websiteUrl: null, issuesUrl: null, sourceUrl: null, wikiUrl: null }
    }
    case 'get_project_versions': await sleep(250); return projectVersions(a.platform as Platform, a.projectId as string, a.filter as VersionFilter)
    case 'install_version': {
      const v = projectVersions(a.platform as Platform, a.projectId as string, {}).find((x) => x.id === a.versionId)
      const file = v?.files.find((f) => f.primary) ?? v?.files[0]
      if (!v || !file) throw new Error('У версии нет файлов')
      if (file.url === null) {
        const blocked: BlockedFile = {
          platform: v.platform, projectId: v.projectId, name: v.name, fileName: file.filename,
          targetPath: `mods/${file.filename}`, downloadPage: file.downloadPage, sha1: null,
        }
        return { installed: [], blocked: [blocked], unresolvedDependencies: [] } satisfies InstallReport
      }
      await fakeTask(`install-${v.id}`, `Установка ${v.name}`, ['Скачивание', 'Проверка хеша'], 450)
      const installed = resourcesFor(a.instanceId as string, a.kind as LocalResourceKind)
      // like core: a newer version of an installed project replaces its old file
      const previous = installed.findIndex((r) => r.origin?.update.modrinth?.['mod-id'] === v.projectId)
      if (previous >= 0) installed.splice(previous, 1)
      installed.unshift({
        fileName: file.filename, enabled: true, size: file.size, isDir: false, modified: new Date().toISOString(),
        metadata: { id: v.projectId, name: v.name, version: v.versionNumber, authors: [], description: null, icon: null, loader: null },
        origin: { name: v.name, filename: file.filename, update: { modrinth: { 'mod-id': v.projectId, version: v.id } } },
      })
      return {
        installed: [{ platform: v.platform, projectId: v.projectId, name: v.name, fileName: file.filename, isDependency: false }],
        blocked: [], unresolvedDependencies: [],
      } satisfies InstallReport
    }
    case 'list_local_resources': return clone(resourcesFor(a.instanceId as string, a.kind as LocalResourceKind))
    case 'toggle_resource': {
      const r = resourcesFor(a.instanceId as string, a.kind as LocalResourceKind).find((x) => x.fileName === a.fileName)
      if (r) r.enabled = a.enabled as boolean
      return undefined
    }
    case 'delete_resource': {
      const list = resourcesFor(a.instanceId as string, a.kind as LocalResourceKind)
      const idx = list.findIndex((x) => x.fileName === a.fileName)
      if (idx >= 0) list.splice(idx, 1)
      return undefined
    }
    case 'fix_nested_pack': {
      const r = resourcesFor(a.instanceId as string, a.kind as LocalResourceKind).find((x) => x.fileName === a.fileName)
      const had = !!r?.nestedRoot
      if (r) r.nestedRoot = null
      return had
    }
    case 'compress_pack':
      await sleep(400)
      return { token: 1, folderBytes: 48_000_000, zipBytes: 21_500_000, fileCount: 312 }
    case 'replace_pack_with_zip': {
      const list = resourcesFor(a.instanceId as string, a.kind as LocalResourceKind)
      const r = list.find((x) => x.fileName === a.fileName)
      if (!r) throw new Error('not found')
      r.fileName = `${r.fileName}.zip`
      r.isDir = false
      r.size = 21_500_000
      return r.fileName
    }
    case 'save_compressed_pack':
    case 'discard_compressed_pack':
      return undefined
    case 'check_updates': {
      await sleep(700)
      return resourcesFor(a.instanceId as string, a.kind as LocalResourceKind)
        .filter((r) => r.origin?.update.modrinth && !r.origin['x-prismlauncher-lock-update'])
        .slice(0, 3)
        .map((r): AvailableUpdate => ({
          fileName: r.fileName, name: r.metadata?.name ?? r.fileName, currentVersion: r.metadata?.version ?? '',
          latest: projectVersions('modrinth', r.origin!.update.modrinth!['mod-id'], {})[0]!,
        }))
    }
    case 'list_worlds': return clone(worldsFor(a.instanceId as string))
    case 'rename_world': {
      notRunning(a.instanceId)
      const world = findWorld(a.instanceId as string, a.dirName)
      world.name = (a.name as string).trim()
      if (a.renameFolder) world.dirName = uniqueName(worldsFor(a.instanceId as string).filter((w) => w !== world).map((w) => w.dirName), world.name)
      return world.dirName
    }
    case 'copy_world': {
      notRunning(a.instanceId)
      const list = worldsFor(a.instanceId as string)
      const source = findWorld(a.instanceId as string, a.dirName)
      const name = (a.name as string).trim()
      const copy: World = { ...clone(source), name, dirName: uniqueName(list.map((w) => w.dirName), name) }
      list.unshift(copy)
      return copy.dirName
    }
    case 'delete_world': {
      notRunning(a.instanceId)
      const list = worldsFor(a.instanceId as string)
      list.splice(list.indexOf(findWorld(a.instanceId as string, a.dirName)), 1)
      return undefined
    }
    case 'backup_world': {
      notRunning(a.instanceId)
      await sleep(500)
      return (a.destination as string | undefined) ?? `C:\\_k0t1k\\instances\\${String(a.instanceId)}\\backups\\${String(a.dirName)} 2026-01-01_12-00-00.zip`
    }
    case 'open_world_folder': return undefined
    case 'open_content_folder': return undefined
    case 'open_config_folder': return undefined
    case 'reset_world_icon': {
      notRunning(a.instanceId)
      const world = worldsFor(a.instanceId as string).find((w) => w.dirName === a.dirName)
      if (world) world.icon = null
      return undefined
    }
    case 'import_world': {
      notRunning(a.instanceId)
      const list = worldsFor(a.instanceId as string)
      const base = fileNameOf(a.path, 'World').replace(/\.zip$/i, '')
      const world: World = { dirName: uniqueName(list.map((w) => w.dirName), base), name: base, gameMode: 'survival', hardcore: false, versionName: '1.21.1', lastPlayed: new Date().toISOString(), seed: '12345', icon: null, size: 9_000_000 }
      list.unshift(world)
      return world.dirName
    }
    case 'list_datapacks': return clone(datapacksFor(a.instanceId as string, a.world as string))
    case 'toggle_datapack': {
      notRunning(a.instanceId)
      const pack = datapacksFor(a.instanceId as string, a.world as string).find((x) => x.fileName === a.fileName)
      if (pack) pack.enabled = a.enabled as boolean
      return undefined
    }
    case 'delete_datapack': {
      notRunning(a.instanceId)
      const list = datapacksFor(a.instanceId as string, a.world as string)
      const idx = list.findIndex((x) => x.fileName === a.fileName)
      if (idx >= 0) list.splice(idx, 1)
      return undefined
    }
    case 'add_datapack': {
      notRunning(a.instanceId)
      const list = datapacksFor(a.instanceId as string, a.world as string)
      const fileName = uniqueName(list.map((x) => x.fileName), fileNameOf(a.path, 'pack.zip'))
      list.unshift({ fileName, enabled: true, size: 120_000, isDir: false, modified: new Date().toISOString(), metadata: null, origin: null })
      return fileName
    }
    case 'install_datapack': {
      notRunning(a.instanceId)
      const v = projectVersions(a.platform as Platform, a.projectId as string, {}).find((x) => x.id === a.versionId)
      if (!v) throw new Error('У версии нет файлов')
      const fileName = v.files[0]!.filename.replace(/\.jar$/, '.zip')
      await fakeTask(`datapack-${v.id}`, `Установка ${v.name}`, ['Скачивание', 'Проверка хеша'], 450)
      datapacksFor(a.instanceId as string, a.world as string).unshift({
        fileName, enabled: true, size: v.files[0]!.size, isDir: false, modified: new Date().toISOString(),
        metadata: { id: v.projectId, name: v.name, version: v.versionNumber, authors: [], description: null, icon: null, loader: null },
        origin: { name: v.name, filename: fileName, update: { modrinth: { 'mod-id': v.projectId, version: v.id } } },
      })
      return { installed: [{ platform: v.platform, projectId: v.projectId, name: v.name, fileName, isDependency: false }], blocked: [], unresolvedDependencies: [] } satisfies InstallReport
    }
    case 'list_media': return clone(instances.flatMap((instance) => screenshotsFor(instance.id).map((shot) => ({ ...shot, instanceId: instance.id, instanceName: instance.name, source: 'screenshots', kind: 'image' }))))
    case 'read_media_for_edit': {
      if (a.source !== 'screenshots' || typeof a.instanceId !== 'string') throw new Error('Invalid media source')
      const shot = screenshotsFor(a.instanceId).find((x) => x.fileName === a.fileName)
      if (!shot) throw new Error('Media file not found')
      return (await fetch(shot.path)).arrayBuffer()
    }
    case 'copy_edited_image': throw new Error('Native image clipboard is unavailable in the browser mock')
    case 'load_screenshot_annotations':
    case 'save_screenshot_annotations':
    case 'preview_screenshot_edit':
    case 'save_screenshot_edit':
    case 'copy_screenshot_edit': throw new Error('The Rust screenshot editor is unavailable in the browser mock')
    case 'open_media_with':
    case 'copy_media_file': throw new Error('Native media actions are unavailable in the browser mock')
    case 'open_media':
    case 'reveal_media':
    case 'open_media_folder': return undefined
    case 'delete_media':
    case 'rename_media': {
      const list = screenshotsFor(a.instanceId as string)
      const idx = list.findIndex((x) => x.fileName === a.fileName)
      if (idx < 0) throw new Error('Media file not found')
      if (cmd === 'delete_media') list.splice(idx, 1)
      else {
        const name = a.newName as string
        if (!name || /[\\/:*?"<>|\x00-\x1f\x7f]/.test(name) || !/\.(png|jpe?g)$/i.test(name) || list.some((x) => x.fileName === name)) throw new Error('Invalid or existing media file name')
        const shot = list[idx]!
        shot.path = shot.path.slice(0, shot.path.length - shot.fileName.length) + name
        shot.fileName = name
      }
      return undefined
    }
    case 'list_screenshots': return clone(screenshotsFor(a.instanceId as string))
    case 'open_screenshot':
    case 'open_screenshots_folder': return undefined
    case 'delete_screenshot': {
      const list = screenshotsFor(a.instanceId as string)
      const idx = list.findIndex((x) => x.fileName === a.fileName)
      if (idx >= 0) list.splice(idx, 1)
      return undefined
    }
    case 'game_options': return clone(optionsFor(a.instanceId as string))
    case 'set_game_options': {
      notRunning(a.instanceId)
      const list = optionsFor(a.instanceId as string) ?? []
      for (const change of a.changes as GameOption[]) {
        const existing = list.find((o) => o.key === change.key)
        if (existing) existing.value = change.value
        else list.push({ ...change })
      }
      optionsByInstance.set(a.instanceId as string, list)
      return undefined
    }
    case 'list_servers': return clone(serversFor(a.instanceId as string))
    case 'add_server': notRunning(a.instanceId); serversFor(a.instanceId as string).push(clone(a.server as Server)); return undefined
    case 'update_server': notRunning(a.instanceId); Object.assign(serverAt(a.instanceId, a.index), clone(a.server as Server)); return undefined
    case 'remove_server': notRunning(a.instanceId); serversFor(a.instanceId as string).splice(a.index as number, 1); return undefined
    case 'move_server': {
      notRunning(a.instanceId)
      const list = serversFor(a.instanceId as string)
      const [moved] = list.splice(a.from as number, 1)
      if (!moved) throw new Error(`server ${String(a.from)} does not exist`)
      list.splice(a.to as number, 0, moved)
      return undefined
    }
    case 'ping_server': return pingServer(a.address as string)
    case 'import_modpack_file': {
      const path = a.path as string
      const inst = newInstance({
        id: nextId('inst'), name: (a.name as string | undefined) || (path.split(/[\\/]/).pop() ?? 'Модпак').replace(/\.(mrpack|zip)$/i, ''),
        icon: 'gem', group: 'Модпаки', components: components('1.20.1', { id: 'fabric', version: '0.16.10' }),
      })
      await fakeTask(`import-${inst.id}`, `Импорт ${inst.name}`, ['Чтение манифеста', 'Скачивание модов', 'Применение overrides'], 450)
      instances.push(inst)
      return clone({ instance: inst, blocked: [] } satisfies ModpackImport)
    }
    case 'find_prism_instances': {
      await sleep(300)
      return [
        { path: 'C:\\Users\\user\\AppData\\Roaming\\PrismLauncher\\instances\\Fabulously Optimized', name: 'Fabulously Optimized', minecraftVersion: '1.21.1', loader: 'Fabric 0.16.10', launcher: 'Prism', launcherDir: 'C:\\Users\\user\\AppData\\Roaming\\PrismLauncher', declaredLoader: 'fabric', modLoader: null },
        { path: 'C:\\Users\\user\\AppData\\Roaming\\PrismLauncher\\instances\\1.8.9', name: 'Old PvP', minecraftVersion: '1.8.9', loader: null, launcher: 'Prism', launcherDir: 'C:\\Users\\user\\AppData\\Roaming\\PrismLauncher', declaredLoader: null, modLoader: null },
        { path: 'C:\\Users\\user\\Desktop\\PrismLauncher-Portable\\instances\\1.21.11', name: '1.21.11', minecraftVersion: '1.21.11', loader: 'NeoForge 21.11.48', launcher: 'Prism', launcherDir: 'C:\\Users\\user\\Desktop\\PrismLauncher-Portable', declaredLoader: 'neoForge', modLoader: 'fabric' },
      ] satisfies PrismInstanceInfo[]
    }
    case 'discover_launcher_instances': {
      await fakeTask('discover:launchers', 'Поиск лаунчеров', ['Поиск лаунчеров'], 900)
      return invoke('find_prism_instances', {})
    }
    case 'import_prism_instance': {
      const path = a.path as string
      const loader = (a.loader as LoaderId | undefined) ?? 'fabric'
      const inst = newInstance({
        id: nextId('inst'), name: path.split(/[\\/]/).pop() ?? 'Prism', icon: 'gem', components: components('1.21.1', { id: loader, version: '0.16.10' }),
      })
      await fakeTask(`prism:${path}`, `Импорт ${inst.name}`, ['Копирование файлов'], 600)
      instances.push(inst)
      return clone({ instance: inst, blocked: [] } satisfies ModpackImport)
    }
    case 'import_modpack_url': {
      const url = a.url as string
      const inst = newInstance({
        id: nextId('inst'), name: (a.name as string | undefined) || decodeURIComponent(url.split(/[/?#]/).filter(Boolean).pop() ?? 'Модпак').replace(/\.(mrpack|zip)$/i, ''),
        icon: 'gem', components: components('1.20.1', { id: 'fabric', version: '0.16.10' }),
      })
      await fakeTask(`import-${inst.id}`, `Импорт ${inst.name}`, ['Скачивание файла', 'Чтение манифеста', 'Скачивание модов'], 450)
      instances.push(inst)
      return clone({ instance: inst, blocked: [] } satisfies ModpackImport)
    }
    case 'ftb_search_packs': {
      await sleep(300)
      const needle = (a.query as string).toLowerCase()
      return ftbPacks.filter((p) => p.name.toLowerCase().includes(needle))
    }
    case 'ftb_pack_versions': {
      await sleep(200)
      const pack = ftbPacks.find((p) => p.id === a.packId)!
      return [3, 2, 1].map((n, i): FtbVersion => ({
        id: pack.id * 100 + n, name: `1.${n}.0`, type: i === 1 ? 'beta' : 'release', updated: daysAgo(i * 30),
        minecraftVersion: '1.21.1', loader: { id: 'neoForge', version: '21.1.172' },
      }))
    }
    case 'install_ftb_pack': {
      const pack = ftbPacks.find((p) => p.id === a.packId)!
      const inst = newInstance({ id: nextId('inst'), name: (a.name as string | undefined) || pack.name, icon: 'flame', components: components('1.21.1', { id: 'neoForge', version: '21.1.172' }) })
      await fakeTask(`ftb-${inst.id}`, `Установка ${inst.name}`, ['Манифест', 'Скачивание модов', 'Конфиги'], 450)
      instances.push(inst)
      return clone({ instance: inst, blocked: [] } satisfies ModpackImport)
    }
    case 'install_modpack_version': {
      const v = projectVersions(a.platform as Platform, a.projectId as string, {})[0]!
      const inst = newInstance({
        id: nextId('inst'), name: (a.name as string | undefined) || v.name, icon: 'gem', group: 'Модпаки',
        components: components(v.gameVersions[0] ?? '1.20.1', { id: 'fabric', version: '0.16.10' }),
        managedPack: { platform: v.platform === 'modrinth' ? 'modrinth' : 'curseforge', projectId: v.projectId, versionId: v.id, name: v.name, versionName: v.versionNumber },
      })
      await fakeTask(`pack-${inst.id}`, `Установка ${v.name}`, ['Скачивание пакета', 'Скачивание модов', 'Применение overrides'], 450)
      instances.push(inst)
      const blocked: BlockedFile[] = v.platform === 'curseForge'
        ? [{ platform: v.platform, projectId: '306612', name: 'Blocked Example Mod', fileName: 'blocked-example.jar', targetPath: 'mods/blocked-example.jar',
            downloadPage: 'https://www.curseforge.com/minecraft/mc-mods/blocked-example/files/1', sha1: null }]
        : []
      return clone({ instance: inst, blocked } satisfies ModpackImport)
    }
    case 'update_modpack': {
      const inst = findInstance(a.instanceId)
      const pack = inst.managedPack
      if (!pack) throw new Error('Экземпляр установлен не из модпака')
      const platform: Platform = pack.platform === 'modrinth' ? 'modrinth' : 'curseForge'
      const v = projectVersions(platform, pack.projectId, {}).find((x) => x.id === a.versionId)
      if (!v) throw new Error('Версия модпака не найдена')
      await fakeTask(`pack-update-${inst.id}`, `Обновление ${inst.name}`, ['Скачивание пакета', 'Резервная копия mods', 'Обновление файлов', 'Применение overrides'], 450)
      inst.managedPack = { ...pack, versionId: v.id, versionName: v.versionNumber }
      return clone({ instance: inst, blocked: [] } satisfies ModpackImport)
    }
    case 'list_export_entries': return exportEntries(findInstance(a.instanceId), a.dir as string)
    case 'export_instance': {
      const inst = findInstance(a.instanceId)
      const request = a.request as ExportRequest
      await fakeTask(`export-${inst.id}`, `Экспорт ${inst.name}`, ['Хеширование файлов', 'Поиск на платформе', 'Упаковка'], 450)
      return request.format === 'instance' ? null : ({ listed: 12, overrides: 5 } satisfies PackExportReport)
    }
    case 'add_local_files_to_instance': {
      findInstance(a.instanceId)
      const report: AddFilesReport = { added: [], skipped: [], fixedNested: [] }
      for (const path of a.paths as string[]) {
        const fileName = path.split(/[\\/]/).pop() ?? path
        const extension = fileName.split('.').pop()?.toLowerCase()
        const kind = (a.kind as LocalResourceKind | null) ?? (extension === 'jar' ? 'mod' : extension === 'zip' ? 'resourcePack' : null)
        if (!kind || (extension !== 'jar' && extension !== 'zip')) {
          report.skipped.push({ path, reason: a.kind ? 'unsupportedType' : 'unknownType' })
          continue
        }
        resourcesFor(a.instanceId as string, kind).unshift({
          fileName, enabled: true, size: 900_000, isDir: false, modified: new Date().toISOString(),
          metadata: { id: fileName, name: fileName.replace(/\.[^.]+$/, ''), version: null, authors: [], description: null, icon: null, loader: null },
          origin: null,
        })
        report.added.push({ fileName, kind })
      }
      return report
    }
    case 'scan_blocked_files': {
      // the file "shows up in Downloads" on the third poll
      const polls = (blockedPolls.get(a.instanceId as string) ?? 0) + 1
      blockedPolls.set(a.instanceId as string, polls)
      const paths = (a.files as BlockedFile[]).map((f) => f.targetPath)
      return (polls >= 3 ? { found: paths, missing: [] } : { found: paths.slice(0, polls - 1), missing: paths.slice(polls - 1) }) satisfies BlockedScan
    }
    case 'get_downloads_dir': return 'C:\\Users\\Player\\Downloads'
    case 'save_text_file': return undefined
    case 'clear_overlay_history': return undefined
    case 'set_overlay_theme': return undefined
    case 'set_update_lock': {
      const r = resourcesFor(a.instanceId as string, a.kind as LocalResourceKind).find((x) => x.fileName === a.fileName)
      if (!r?.origin) throw new Error('У файла нет метаданных')
      r.origin['x-prismlauncher-lock-update'] = a.locked as boolean
      return undefined
    }
    default: {
      const plugin = await pluginCommand(cmd, a, pluginContext, input instanceof Uint8Array ? input : undefined, headers)
      if (plugin) return plugin.value
      throw new Error(`mock: неизвестная команда ${cmd}`)
    }
  }
}

const pluginContext: PluginMockContext = {
  resourcesFor,
  emitProgress,
  minecraftVersion: (instanceId) => findInstance(instanceId).components.find((c) => c.uid === COMPONENT_MINECRAFT)?.version ?? '',
}
installTestHook(pluginContext)

export const mockBackend = {
  invoke,
  /** Drag & drop has no real paths in a browser; tests can `emit('drag-drop', ...)` through this listener. */
  dragDrop: async (cb: (event: DragDropEvent) => void) => mockBackend.listen('drag-drop', (payload) => cb(payload as DragDropEvent)),
  listen: async (event: string, cb: (payload: unknown) => void) => {
    let set = listeners.get(event)
    if (!set) listeners.set(event, (set = new Set()))
    set.add(cb)
    return () => void set.delete(cb)
  },
}
