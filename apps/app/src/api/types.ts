// Frontend <-> backend contract types. They mirror what `k0t1k-core` serialises (camelCase JSON, which
// is also the on-disk format), so a field's `null` means a Rust `Option::None`. The few exceptions are
// thin Rust view types: `Instance` (+ `id`), `JavaInstall` (+ `source`), local resource icons and `World`.
// Timestamps are ISO-8601 strings (UTC), durations are seconds, sizes are bytes, memory is MiB.

import type { Language } from '../i18n'

/** Component uids follow Prism meta. */
export const COMPONENT_MINECRAFT = 'net.minecraft'
export const LOADER_UIDS = {
  fabric: 'net.fabricmc.fabric-loader',
  quilt: 'org.quiltmc.quilt-loader',
  forge: 'net.minecraftforge',
  neoForge: 'net.neoforged',
} as const
export type LoaderId = keyof typeof LOADER_UIDS

/** Game clients (alternatives to the mod loaders, never combined with one); their uids are owned by the launcher. */
export const CLIENT_UIDS = { labymod4: 'net.labymod.labymod4' } as const
export type ClientId = keyof typeof CLIENT_UIDS

/** The terms a client asks the user to accept before its first use. */
export interface ClientTerms {
  text: string
  accepted: boolean
}

export type WorkshopTarget = '1.20.1' | '1.21.1'
export interface WorkshopInfo {
  ticket: number; name: string; recipes: string[]; imported: boolean; issue: string | null; builtFor: WorkshopTarget | null
}
export interface WorkshopOrigin { catalog: string; title: string; sources: string | null }

export interface InstanceComponent {
  uid: string
  version: string
  dependencyOnly: boolean
  /** Kept in the list but not launched; absent means enabled. */
  disabled?: boolean
}

export interface Playtime {
  totalSecs: number
  lastSecs: number
}

export interface ManagedPack {
  /** Note: lowercase here, unlike `Platform`. */
  platform: 'modrinth' | 'curseforge'
  projectId: string
  versionId: string
  name: string
  versionName: string
}

export interface JavaSettings {
  path: string | null
  autoSelect: boolean
  autoDownload: boolean
}
export interface MemorySettings {
  minMib: number
  maxMib: number
  /** Choose the heap and GC flags at launch; minMib and maxMib are then ignored. */
  auto: boolean
}
export interface WindowSettings {
  width: number
  height: number
  maximized: boolean
}
export interface CommandSettings {
  preLaunch: string
  postExit: string
  wrapper: string
}

/** Per-instance override groups; a missing group inherits the global value. */
export interface InstanceSettings {
  java?: JavaSettings | null
  memory?: MemorySettings | null
  jvmArgs?: string | null
  window?: WindowSettings | null
  commands?: CommandSettings | null
  env?: Record<string, string> | null
  /** `null`/absent follows the global setting. */
  overlay?: boolean | null
  /** Saved values for inactive override groups; never used when launching. */
  inactive?: Pick<InstanceSettings, 'java' | 'memory' | 'jvmArgs' | 'window' | 'commands'> | null
}

/** Folders that can be shared between instances; mods, config and saves never are. */
export const SHARED_FOLDERS = ['resourcepacks', 'shaderpacks', 'screenshots', 'servers'] as const
export type SharedFolder = (typeof SHARED_FOLDERS)[number]

export interface Instance {
  id: string
  name: string
  /** Built-in icon key (see InstanceIcon.vue), or `custom:<file name>` for an image in the instance folder. */
  icon: string
  group: string | null
  components: InstanceComponent[]
  created: string
  lastPlayed: string | null
  playtime: Playtime
  managedPack: ManagedPack | null
  notes: string
  settings: InstanceSettings
  /** Game folders linked to the folder shared with other instances (`shared/<folder>`). */
  sharedFolders: SharedFolder[]
  /** Server (`host` or `host:port`) the game joins on every launch. */
  joinServer?: string | null
}

/** An instance whose `instance.json` could not be read. */
export interface BrokenInstance {
  id: string
  error: string
}

export interface InstanceListing {
  instances: Instance[]
  errors: BrokenInstance[]
}

/** Fields editable through `update_instance_settings`. */
export interface InstanceSettingsUpdate {
  icon: string
  notes: string
  sharedFolders: SharedFolder[]
  joinServer?: string | null
  settings: InstanceSettings
}

export interface CreateInstanceRequest {
  name: string
  group?: string
  icon: string
  minecraftVersion: string
  loader?: { id: LoaderId; version: string }
  /** Excludes `loader`. */
  client?: ClientId
}

export type ThemeId = 'k0t1k' | 'light' | 'amoled' | 'mint'

/**
 * A user-made theme: a built-in `base` plus CSS variable overrides. Color keys are variable names without the
 * leading `--` (`[a-z0-9-]`), values are CSS colors; the backend rejects values outside `^[#a-zA-Z0-9(),.%\s-]{1,64}$`.
 */
export interface CustomTheme {
  id: string
  name: string
  base: ThemeId
  colors: Record<string, string>
}

/** The resolved colours of the current theme, as the in-game overlay reads them (`token` is a `--c-*` name without the prefix, values `#rrggbb`). */
export interface OverlayTheme {
  id: string
  name: string
  dark: boolean
  colors: Record<string, string>
}

export type AccountKind = 'offline' | 'microsoft' | 'elyby'

/** The public account list; tokens never reach the UI. */
export interface Account {
  id: string
  name: string
  kind: AccountKind
}

/** Step of the Microsoft sign-in; the event marks its start. */
export type LoginStage = 'waiting' | 'microsoft' | 'xbox' | 'minecraft' | 'profile' | 'done'

/** Microsoft device code the user enters at `verificationUri`. */
export interface DeviceCodeInfo {
  userCode: string
  verificationUri: string
  expiresIn: number
}

/** `twoFactorRequired`: ask for the TOTP code and call elyby_login again with it. */
export interface ElybyLoginResult {
  account: Account | null
  twoFactorRequired: boolean
}

/** `alreadyExists`: the account is already signed in; nothing was imported until import_account is repeated with `overwrite`. */
export interface AccountImportResult {
  account: Account
  alreadyExists: boolean
}

/** What the window does while a game runs: destroy it (frees the web view's memory), hide it, or leave it. */
export type OnGameLaunch = 'hide_to_tray' | 'keep_open'
/** What the window's close button does: close to the tray or exit the launcher. */
export type OnClose = 'tray' | 'exit'

export interface GlobalSettings {
  java: JavaSettings
  memory: MemorySettings
  jvmArgs: string
  window: WindowSettings
  commands: CommandSettings
  env: Record<string, string>
  playtime: { record: boolean; show: boolean; totalSecs: number }
  /**
   * `theme` is a built-in `ThemeId`, the id of one of `customThemes` or a theme file (`file:<name>`).
   * `catPack`: null = no cat, `mascot` = the built-in one, else a `CatPack.id`. `iconSet`: null = built-in icons, else an `IconSet.id`.
   */
  ui: { language: Language; theme: string; liteMode: boolean; customThemes: CustomTheme[]; catPack?: string | null; iconSet?: string | null; windowControls: WindowControlsSide; scale?: number | null; font?: string | null }
  behavior: { onGameLaunch: OnGameLaunch; onClose: OnClose }
  discord: { enabled: boolean }
  overlay: { enabled: boolean }
  updates: { checkOnStartup: boolean }
  proxy: { enabled: boolean; endpoint: string; passToMinecraft: boolean }
  /** Owned by the onboarding commands: `save_settings` never overwrites it. */
  onboarding: {
    keepPortableAt: string | null
    createdShortcuts: string[]
    /** The first-run welcome (language, account, first instance) was completed or skipped. */
    welcomeDone: boolean
    /** The "Getting started" checklist was dismissed. */
    checklistHidden: boolean
    /** The hints shown when the first instance is opened were seen. */
    instanceTourDone: boolean
  }
  /** Folders that new instances (and imported modpacks) share. */
  sharedFoldersDefault: SharedFolder[]
  accounts: Account[]
  selectedAccountId: string | null
  /** Owned by `accept_client_terms`: `save_settings` never overwrites it. Keys such as `labymod4`. */
  acceptedClientTerms: string[]
}

export interface JavaInstall {
  path: string
  /** Display string, e.g. `21.0.7` or `1.8.0_392`. */
  version: string
  major: number
  /** Raw `os.arch`, e.g. `amd64`. */
  arch: string
  vendor: string
  is64bit: boolean
  /** `managed` = downloaded by the launcher, `system` = detected on the machine. */
  source: 'managed' | 'system'
}

export interface SystemInfo {
  totalRamMib: number | null
  os: string
  appVersion: string
  dataDir: string
  /** The app keeps its data next to the executable. */
  portable: boolean
  /** Folder of the executable. */
  exeDir: string
}

/** A launcher release newer than the running one. `notes` is the release body, plain text. */
export interface ReleaseInfo {
  version: string
  /** The release page on GitHub, where the release notes are. */
  notesUrl: string
}

/**
 * Result of `check_for_update`. `unavailable` = no release can be read (none published, or the repository is private).
 * `installBlocked` is the reason installing is impossible from here (development build, unknown exe path), else null.
 */
export type UpdateStatus = {
  currentVersion: string
  /** GitHub limited requests or could not be reached right now; the next check may work. */
  delayed: boolean
  installBlocked: string | null
} & ({ status: 'upToDate' | 'unavailable' } | { status: 'available'; release: ReleaseInfo })

/** Why the launcher asks where to live: its folder is Desktop/Downloads/Documents, or it runs from the temp folder (a zip). */
export interface OnboardingInfo {
  reason: 'folder' | 'temp'
  exeDir: string
  /** Folder of the recommended install. */
  defaultTarget: string
}

/** What the previous launcher process left to tell the user after an install. */
export interface RelocationReport {
  installedTo: string | null
  /** Entries of the old folder that were moved to the new one. */
  moved: string[]
  /** Things that could not be moved, deleted or created, each with the path where it is. */
  problems: string[]
}

export interface UninstallPlan {
  /** The launcher's content in these folders is deleted; other files in them stay. */
  folders: string[]
  shortcuts: string[]
}

/** An entry of a Prism meta version list. `type` is `release`/`snapshot`/`old_beta`/`old_alpha` for Minecraft. */
export interface VersionEntry {
  version: string
  type: string | null
  releaseTime: string
  recommended: boolean
}
export type MinecraftVersion = VersionEntry
export type LoaderVersion = VersionEntry

// ---- content ----

export type Platform = 'modrinth' | 'curseForge'
export type ResourceKind = 'mod' | 'resourcePack' | 'shaderPack' | 'dataPack' | 'modpack' | 'world'
/** Kinds that exist as files inside an instance and can be installed into it. */
export type LocalResourceKind = Exclude<ResourceKind, 'modpack' | 'world'>

export type ContentSort = 'relevance' | 'downloads' | 'follows' | 'newest' | 'updated' | 'popularity' | 'name'

export interface ContentFilterOptions {
  categories: { id: string; label: string; group: string | null; parentId: string | null }[]
  loaders: { id: string; label: string }[]
}

export interface SearchQuery {
  platform: Platform
  kind: ResourceKind
  query: string
  gameVersion?: string
  loader?: LoaderId
  searchLoaders?: string[]
  categories?: string[]
  sort?: ContentSort
  openSource?: boolean
  environments?: string[]
  excludedDisclosures?: string[]
  offset: number
  limit: number
}

export interface SearchHit {
  platform: Platform
  projectId: string
  slug: string
  title: string
  description: string
  author: string
  iconUrl: string | null
  downloads: number
  categories: string[]
}

export interface Project {
  platform: Platform
  id: string
  slug: string
  title: string
  description: string
  body: string | null
  gallery: string[]
  iconUrl: string | null
  kind: ResourceKind | null
  side: 'client' | 'server' | 'both' | null
  authors: string[]
  categories: string[]
  websiteUrl: string | null
  issuesUrl: string | null
  sourceUrl: string | null
  wikiUrl: string | null
}

export interface SearchPage {
  hits: SearchHit[]
  offset: number
  totalHits: number
}

export interface VersionFilter {
  gameVersion?: string
  loader?: LoaderId
}

export interface VersionFile {
  /** `null` when the author disabled third-party downloads (CurseForge); see `downloadPage`. */
  url: string | null
  /** Page where the user can download a file with no `url` by hand. */
  downloadPage: string | null
  filename: string
  size: number
  hashes: { sha1: string | null; sha512: string | null }
  primary: boolean
}

export interface ProjectVersion {
  platform: Platform
  id: string
  projectId: string
  name: string
  versionNumber: string
  releaseType: 'release' | 'beta' | 'alpha'
  gameVersions: string[]
  loaders: LoaderId[]
  files: VersionFile[]
  dependencies: { projectId: string | null; versionId: string | null; kind: 'required' | 'optional' | 'embedded' | 'incompatible' }[]
  published: string
}

export interface ResourceMetadata {
  id: string
  name: string
  version: string | null
  authors: string[]
  description: string | null
  /** `data:image/png;base64,...` URL of the embedded icon. */
  icon: string | null
  loader: LoaderId | null
}

/** The packwiz `.pw.toml` entry that describes where a local file came from (only the fields the UI reads). */
export interface PwMod {
  name: string
  filename: string
  /** Set by the user (or by a modpack install): bulk updates skip this file. */
  'x-prismlauncher-lock-update'?: boolean
  update: {
    modrinth?: { 'mod-id': string; version: string }
    curseforge?: { 'file-id': number; 'project-id': number }
  }
}

/** What `compress_pack` made: sizes of the folder and the zip, kept in the backend under `token`. */
export interface CompressedPackInfo {
  token: number
  folderBytes: number
  zipBytes: number
  fileCount: number
}

export interface LocalResource {
  fileName: string
  enabled: boolean
  size: number
  isDir: boolean
  modified: string | null
  metadata: ResourceMetadata | null
  origin: PwMod | null
  /** The pack's `pack.mcmeta` lies inside this extra folder (`"Folder/"`), so Minecraft does not see the pack. */
  nestedRoot?: string | null
}

export interface AvailableUpdate {
  fileName: string
  name: string
  currentVersion: string
  latest: ProjectVersion
}

export type GameMode = 'survival' | 'creative' | 'adventure' | 'spectator'

/** A world of `saves/`; details come from `level.dat` and are null when the file lacks them or cannot be read. */
export interface World {
  /** Folder name under `saves/`. */
  dirName: string
  /** `LevelName`; the folder name for an unreadable world. */
  name: string
  gameMode: GameMode | null
  hardcore: boolean | null
  versionName: string | null
  lastPlayed: string | null
  /** Decimal string: a 64-bit seed does not fit a JS number. */
  seed: string | null
  /** `data:image/png;base64,...` of `icon.png`. */
  icon: string | null
  size: number
}

export type MediaSource = 'screenshots' | 'videos' | 'recordings' | 'sharedScreenshots' | 'sharedVideos'
export interface MediaItem {
  fileName: string
  path: string
  size: number
  modified: number
  instanceId: string | null
  instanceName: string | null
  source: MediaSource
  kind: 'image' | 'video'
}

export interface ScreenshotTextStyle {
  family?: string
  bold?: boolean
  italic?: boolean
  underline?: boolean
  align?: 'left' | 'center' | 'right'
  background?: [number, number, number, number]
}

/** Screenshot edit coordinates use pixels of the original, not its scaled preview. */
export interface ScreenshotEditDocument {
  crop: { x: number; y: number; width: number; height: number }
  marks: {
    tool: 'arrow' | 'line' | 'pen' | 'rectangle' | 'ellipse' | 'text' | 'step' | 'highlight' | 'blur' | 'pixelate' | 'redact'
    points: { x: number; y: number }[]
    color: [number, number, number, number]
    width: number
    text: string
    step: number
    fontSize?: number
    blurRadius?: number
    textStyle?: ScreenshotTextStyle
  }[]
}

export interface Screenshot {
  fileName: string
  /** Absolute path; pass it to `fileUrl` to get a URL an <img> can load. */
  path: string
  size: number
  /** Milliseconds since the Unix epoch. */
  modified: number
}

/** `acceptTextures` of `servers.dat`: `prompt` means the tag is absent and the game asks. */
export type ResourcePackPolicy = 'prompt' | 'accept' | 'decline'

export interface Server {
  name: string
  address: string
  resourcePack: ResourcePackPolicy
}

/** One `key:value` line of options.txt; the value is raw (strings keep their quotes). */
export interface GameOption {
  key: string
  value: string
}

export interface ServerStatus {
  /** Plain text, formatting codes removed. */
  motd: string
  version: string
  protocol: number
  online: number
  max: number
  latencyMs: number
  /** `data:image/png;base64,...` as the server sent it. */
  favicon: string | null
}

/** A file the author forbids third parties to download; the user fetches it and drops it into `targetPath`. */
export interface BlockedFile {
  platform: Platform
  projectId: string
  name: string
  fileName: string
  /** Relative to the instance's game folder, e.g. `mods/example.jar`. */
  targetPath: string
  downloadPage: string | null
  sha1: string | null
}

export interface InstallReport {
  installed: { platform: Platform; projectId: string; name: string; fileName: string; isDependency: boolean }[]
  blocked: BlockedFile[]
  /** Unresolved catalog dependencies (`platform:project id`) or local descriptor mod IDs. */
  unresolvedDependencies: string[]
}

export interface ModpackImport {
  instance: Instance
  blocked: BlockedFile[]
}

/** A Prism-family launcher instance found on disk (`find_prism_instances`, `discover_launcher_instances`). */
export interface PrismInstanceInfo {
  /** The instance folder; pass it to `import_prism_instance`. */
  path: string
  name: string
  minecraftVersion: string
  /** The mod loader with its version, e.g. `Fabric 0.15.11`; null for vanilla. */
  loader: string | null
  launcher: 'Prism' | 'MultiMC' | 'PolyMC' | 'UltimMC' | 'Fjord'
  /** The launcher's data folder (holds the instances and settings), to group instances by install; null when unknown. */
  launcherDir: string | null
  /** The loader the instance declares; null for vanilla. */
  declaredLoader: LoaderId | null
  /** The one loader all loader-specific mods target, when it differs from the declared one; null when consistent, mixed or no mods. */
  modLoader: LoaderId | null
}

/** A picture or looping video from the launcher's `catpacks` folder, shown behind the library. */
export interface CatPack {
  id: string
  name: string
  path: string
  kind: 'image' | 'video'
}

/** A folder of `iconsets`: its files replace built-in toolbar and menu icons of the same key. */
export interface IconSet {
  id: string
  name: string
  files: Record<string, string>
}

export interface ThemeFiles {
  themes: CustomTheme[]
  errors: { file: string; error: string }[]
}

export type LauncherFolder = 'instances' | 'java' | 'cache' | 'icons' | 'catpacks' | 'themes' | 'iconsets' | 'logs'

/** A Java runtime the launcher downloaded, with the instances whose launch would pick it. */
export interface ManagedJavaUsage {
  path: string
  /** Runtime folder inside the launcher's `java` folder; what `delete_managed_java` takes. */
  dir: string
  major: number
  usedBy: string[]
  running: boolean
}

/** A Feed The Beast modpack (api.feed-the-beast.com). */
export interface FtbPack {
  id: number
  name: string
  summary: string
  authors: string[]
  iconUrl: string | null
  installs: number
  updated: string
  tags: string[]
}

export interface FtbVersion {
  id: number
  name: string
  type: string
  updated: string
  minecraftVersion: string
  loader: { id: LoaderId; version: string } | null
}

export type ExportFormat = 'instance' | 'modrinth' | 'curseForge'

export interface ExportRequest {
  format: ExportFormat
  /** Where to save the archive. */
  destination: string
  name: string
  version: string
  summary: string
  /** Game folder paths (`/` separators) left out, each with everything below it. */
  excluded: string[]
}

/** One row of the export file picker: an entry of a game folder directory. */
export interface ExportEntry {
  name: string
  /** Relative to the game folder. */
  path: string
  isDir: boolean
  /** Bytes; `null` for folders. */
  size: number | null
  /** A shared folder: exported as a copy of its content, or skipped. */
  linked: boolean
  /** Unchecked when the picker opens (logs, crash reports, caches). */
  defaultExcluded: boolean
}

/** Result of a Modrinth/CurseForge export: files listed for download and files packed as overrides. */
export interface PackExportReport {
  listed: number
  overrides: number
}

export type SkipReason = 'notAFile' | 'unsupportedType' | 'unknownType' | 'dataPack'

export interface AddFilesReport {
  added: { fileName: string; kind: ResourceKind }[]
  skipped: { path: string; reason: SkipReason }[]
  /** Resource packs that came zipped with an extra top folder and were repaired when added. */
  fixedNested: string[]
}

/** `targetPath`s of blocked files that are now in the instance, and those still missing. */
export interface BlockedScan {
  found: string[]
  missing: string[]
}

// ---- events ----

export interface ProgressEvent {
  /** Stable task id; events with the same id update the same row. */
  task: string
  title?: string
  stage: string
  done: number
  total: number
  /** The task ended successfully. */
  finished?: boolean
  /** The task failed; this is the message. */
  error?: string
}

export type LogStream = 'stdout' | 'stderr' | 'launcher'

export interface GameLogLine {
  /** Numbers lines across all instances; the backend keeps the order, so a larger one is newer. */
  seq: number
  stream: LogStream
  line: string
}

/** One launch of an instance. An instance may have any number of sessions at once. */
export type SessionId = number

/** `game-log` event payload: the backend sends lines in batches. */
export interface GameLogBatch {
  sessionId: SessionId
  lines: GameLogLine[]
}

export type RunState = 'stopped' | 'preparing' | 'running' | 'stopping'

/** `instance-state` event payload: one session changed state. */
export interface InstanceRunState {
  sessionId: SessionId
  instanceId: string
  /** 1 for the first launch of the instance in this app run, 2 for the next, ... Stable for the session. */
  number: number
  state: RunState
  /** Set when the game process has exited, if the OS reported a code. */
  exitCode?: number
}

/** `list_run_states` item: a live session, or (`state: 'stopped'`) a finished one whose log is still kept. */
export interface RunSession {
  sessionId: SessionId
  instanceId: string
  number: number
  state: RunState
  /** ISO time of the launch request. */
  startedAt: string
  /** Set for a crashed session until `dismiss_crash`. */
  crash?: CrashInfo
}

/** How a session ended when the game crashed (it exited on its own with a non-zero code or by a signal). */
export interface CrashInfo {
  /** Absent when a signal ended the process. */
  exitCode: number | null
  /** Path of a crash report or JVM crash log written during the session. */
  crashReport: string | null
  /** Persistent archive entry, if saving succeeded. */
  archiveId?: string
}

/** `game-crashed` event payload. */
export interface GameCrashed extends CrashInfo {
  sessionId: SessionId
  instanceId: string
}

/** `upload_game_log` result: the log page on mclo.gs. */
export interface UploadedLog {
  id: string
  url: string
  raw: string
}
/** Files dragged over the window (real paths, from Tauri's drag-drop events). */
/** `x`/`y`: cursor position in CSS pixels of the window. */
export type DragDropEvent = { type: 'enter' | 'drop'; paths: string[]; x: number; y: number } | { type: 'over'; x: number; y: number } | { type: 'leave' }

// ---- plugins (wasm, see docs/ARCHITECTURE.md) ----

export type PluginId = 'ratscan' | 'packconv' | 'overlay' | 'modpacks-migrator'

export interface PluginInfo {
  id: PluginId
  version: string
  /** Optional plugins have no bundled executable and remain unavailable until installed. */
  source: 'bundled' | 'installed' | 'unavailable'
  enabled: boolean
  /** Files the worker loads (the wasm-bindgen glue and the wasm). */
  files: string[]
  lastCheck: string | null
  error: string | null
  /** The last check hit a rate limit or a network problem; not an error, retried within the hour. */
  delayed: boolean
}

/** RatScan verdicts; the UI shows `malicious` as "dangerous". */
export type ScanVerdict = 'clean' | 'suspicious' | 'malicious' | 'unknown'
export type ScanBadge = 'clean' | 'suspicious' | 'dangerous' | 'unknown'

export interface ScanBrief {
  verdict: ScanVerdict
  riskScore: number | null
  summary: string
  scannedAt: string
}

/** A mod jar of an instance with its cached scan result (`scan` is null when it was not scanned by the running plugin version). */
export interface JarScan {
  fileName: string
  enabled: boolean
  size: number
  sha1: string
  scan: ScanBrief | null
}

export interface ScanEvidence {
  archive_path?: string
  class_name?: string
  method_name?: string
  resource_path?: string
  operation?: string
  value_preview?: string
}

export interface ScanFinding {
  rule_id: string
  category: string
  kind?: string
  severity: 'low' | 'medium' | 'high' | 'critical'
  score_contribution?: number
  scope?: string
  message: string
  evidence?: ScanEvidence[]
}

/** What the RatScan plugin returns for a jar. */
export interface ScanResult {
  summary: string
  report: {
    verdict: ScanVerdict
    risk_score: number
    confidence?: string
    findings: ScanFinding[]
    limitations?: { code: string; message: string }[]
  }
}

/** A zip resource pack's declared formats against the instance's Minecraft version. */
export interface PackCompat {
  fileName: string
  /** Releases the pack declares, like `1.20-1.20.1`; null without a readable `pack.mcmeta`. */
  madeFor: string | null
  mismatch: boolean
}

/** A required mod that is not installed (`installed` null) or installed in a version that does not fit. */
export interface MissingDependency {
  id: string
  /** The version the mod asks for, like `0.8.x`; null when any version would do. */
  wanted: string | null
  installed: string | null
}

/** Who says a mod is made for another Minecraft version: its own descriptor, Modrinth's data for the file, or only the file name. */
export type ModCompatSource = 'descriptor' | 'modrinth' | 'filename'

/** A mod jar that does not fit the instance: another Minecraft version or loader, or a required mod is missing. */
export interface ModCompat {
  fileName: string
  enabled: boolean
  /** What the mod asks of Minecraft, like `>=1.20 <1.21`; null unless the version mismatches. */
  needs: string | null
  minecraftMismatch: boolean
  /** Where `needs` comes from; null unless the version mismatches. */
  source: ModCompatSource | null
  /** Loaders the jar is made for; empty unless the loader mismatches. */
  madeForLoaders: LoaderId[]
  loaderMismatch: boolean
  /** Required mods that no enabled jar of the instance provides in a fitting version. */
  dependencies: MissingDependency[]
}

export interface ConvertReport {
  from: string
  to: string
  target_format: string
  steps: string[]
  warnings: string[]
  files_in: number
  files_out: number
}

export interface RepairReport {
  repaired: { path: string; issues: string[] }[]
  warnings: string[]
  files: number
}

export type WindowControlsSide = 'left' | 'right'

export type AiProvider = 'ollama' | 'openAiCompatible' | 'claude' | 'gemini'
export interface AiSettings { provider: AiProvider; endpoint: string; destination: string; model: string; hasKey: boolean; configured: boolean; openaiConnected: boolean }
export interface AiModelInfo { id: string; displayName?: string }
export interface AiModpackMod { projectId: string; title: string; slug: string; versionId: string; versionName: string }
export interface AiModpackPlan { mods: AiModpackMod[]; unavailable: string[] }
export interface AiCrashPreview { destination: string; provider: AiProvider; model: string; local: boolean; text: string }
