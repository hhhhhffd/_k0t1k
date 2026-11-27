//! Plugins: which copy runs, updates, and the file access the plugin features need. The wasm plugins
//! (RatScan, packconv) run in a Web Worker of the UI, which has no Tauri IPC, so everything a plugin
//! sees is passed to it as bytes by these commands. The overlay agent (a jar for the game's JVM) is
//! updated the same way, and `overlay` hands it to the launch.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Utc};
use k0t1k_core::component::MINECRAFT_UID;
use k0t1k_core::i18n::tr;
use k0t1k_core::error::IoContext;
use k0t1k_core::content::modcompat::{self, ModCompat};
use k0t1k_core::content::{self as core_content, ResourceKind};
use k0t1k_core::packformat;
use k0t1k_core::plugins::{self, KnownPlugin, Manifest, PluginRecord, Resolved, Source};
use k0t1k_core::scancache::{self, ScanEntry};
use k0t1k_core::update;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;
use tauri::ipc::{InvokeBody, Request, Response};

use crate::content::{SHARED_FILES_EDIT, instance_of, shared_resource_folder};
use crate::error::{AppError, CommandResult, blocking};
use crate::state::AppState;

const LAUNCHER_VERSION: &str = env!("CARGO_PKG_VERSION");
/// A mod or pack is read whole into memory for the plugin; anything bigger is not a normal jar.
const MAX_READ_BYTES: u64 = 256 * 1024 * 1024;

/// A known plugin and the manifest of the baseline shipped with the launcher.
struct Entry {
    plugin: KnownPlugin,
    bundled_manifest: &'static str,
    /// Where the baseline lives, relative to this crate (checked by the tests).
    #[cfg_attr(not(test), allow(dead_code))]
    bundled_dir: &'static str,
}

const OVERLAY_ID: &str = "overlay";
/// The agent jar in a release of the overlay plugin.
const OVERLAY_JAR: &str = "k0t1k-overlay.jar";
/// The overlay's baseline is embedded here rather than in the frontend assets: only the launcher reads it.
static BUNDLED_OVERLAY_JAR: &[u8] = include_bytes!("../plugins/overlay/k0t1k-overlay.jar");

const MIGRATOR_ID: &str = "modpacks-migrator";

const ENTRIES: [Entry; 4] = [
    Entry {
        plugin: KnownPlugin { id: "ratscan", repo: "hhhhhffd/ratka_checker" },
        bundled_manifest: include_str!("../../public/plugins/ratscan/plugin.json"),
        bundled_dir: "../public/plugins/ratscan",
    },
    Entry {
        plugin: KnownPlugin { id: "packconv", repo: "hhhhhffd/conventor-mc-rp" },
        bundled_manifest: include_str!("../../public/plugins/packconv/plugin.json"),
        bundled_dir: "../public/plugins/packconv",
    },
    Entry {
        plugin: KnownPlugin { id: MIGRATOR_ID, repo: "hhhhhffd/modpacks-migrator" },
        bundled_manifest: include_str!("../plugins/modpacks-migrator.json"),
        bundled_dir: "",
    },
    Entry {
        plugin: KnownPlugin { id: OVERLAY_ID, repo: "hhhhhffd/_k0t1k-overlay" },
        bundled_manifest: include_str!("../plugins/overlay/plugin.json"),
        bundled_dir: "plugins/overlay",
    },
];

impl Entry {
    fn bundled(&self) -> Manifest {
        serde_json::from_str(self.bundled_manifest).expect("the bundled plugin.json is valid")
    }
}

fn entry(id: &str) -> CommandResult<&'static Entry> {
    ENTRIES.iter().find(|entry| entry.plugin.id == id).ok_or_else(|| AppError::new(format!("unknown plugin {id:?}")))
}

/// Serialises update checks and the state file.
static CHECK_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    id: &'static str,
    version: String,
    source: Source,
    /// File names the worker loads, from the manifest of the running copy.
    files: Vec<String>,
    last_check: Option<DateTime<Utc>>,
    error: Option<String>,
    /// The last check hit a rate limit or a network problem; the UI shows a calm notice, not an error.
    delayed: bool,
    /// Optional plugin is enabled only after explicit user consent.
    enabled: bool,
}

fn resolve(state: &AppState, entry: &Entry) -> (Resolved, Manifest) {
    let bundled = entry.bundled();
    let mut resolved = plugins::resolve(&state.paths, &entry.plugin, LAUNCHER_VERSION, &bundled.version);
    if entry.plugin.id == MIGRATOR_ID {
        if resolved.installed.as_ref().is_some_and(|installed| installed.manifest != bundled) {
            resolved.problem = Some("installed plugin does not match the pinned release".to_owned());
            resolved.installed = None;
        }
        if resolved.installed.is_none() {
            resolved.source = Source::Unavailable;
        }
    }
    if let Some(problem) = &resolved.problem {
        tracing::warn!("the installed plugin {} cannot be used: {problem}", entry.plugin.id);
    }
    let manifest = resolved.installed.as_ref().map_or(bundled, |installed| installed.manifest.clone());
    (resolved, manifest)
}

fn describe(state: &AppState) -> Vec<PluginInfo> {
    let records = plugins::load_states(&state.paths);
    ENTRIES
        .iter()
        .map(|entry| {
            let (resolved, manifest) = resolve(state, entry);
            let record = records.get(entry.plugin.id).cloned().unwrap_or_default();
            PluginInfo {
                id: entry.plugin.id,
                version: resolved.version,
                source: resolved.source,
                files: manifest.files.into_keys().collect(),
                last_check: record.last_check,
                error: resolved
                    .problem
                    .map(|_| {
                        if entry.plugin.id == MIGRATOR_ID {
                            return tr("The installed plugin is damaged or does not match the pinned release.", "Установленный плагин повреждён или не соответствует закреплённому выпуску.").to_owned();
                        }
                        tr(
                            "The downloaded plugin is damaged, the bundled copy is used. Details are in launcher.log.",
                            "Скачанный плагин повреждён, используется встроенный. Подробности в launcher.log.",
                        )
                        .to_owned()
                    })
                    .or(record.error),
                delayed: record.delayed,
                enabled: entry.plugin.id != MIGRATOR_ID || (record.enabled && resolved.source == Source::Installed),
            }
        })
        .collect()
}

#[tauri::command]
pub async fn list_plugins(state: State<'_, AppState>) -> CommandResult<Vec<PluginInfo>> {
    let state = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || describe(&state)).await?)
}

/// Checks the plugins for newer signed releases and installs them; part of the launcher's update check
/// (`update::check_for_update`). Failures are logged and kept per plugin for Settings, a short localized
/// text for a rejected release and a `delayed` flag for a transient problem; the active version never
/// changes on a failure.
pub async fn check_all(state: &AppState) {
    let _guard = CHECK_LOCK.lock().await;
    let client = update::http_client();
    let mut records = plugins::load_states(&state.paths);
    for entry in &ENTRIES {
        // This optional plugin is installed only after explicit consent, never on startup.
        if entry.plugin.id == MIGRATOR_ID { continue; }
        let current = resolve(state, entry).0.version;
        let result = plugins::update(&client, &state.paths, &entry.plugin, LAUNCHER_VERSION, &current).await;
        let record: &mut PluginRecord = records.entry(entry.plugin.id.to_owned()).or_default();
        record.last_check = Some(Utc::now());
        match result {
            Ok(Some(version)) => {
                tracing::info!("plugin {} updated to {version}", entry.plugin.id);
                (record.error, record.delayed) = (None, false);
            }
            Ok(None) => (record.error, record.delayed) = (None, false),
            Err(error) => {
                tracing::warn!("plugin {} update failed: {error}", entry.plugin.id);
                record.delayed = update::is_transient(&error);
                record.error = (!record.delayed).then(|| {
                    tr(
                        "The plugin update could not be verified or installed. Details are in launcher.log.",
                        "Не удалось проверить или установить обновление плагина. Подробности в launcher.log.",
                    )
                    .to_owned()
                });
            }
        }
    }
    if let Err(error) = plugins::save_states(&state.paths, &records) {
        tracing::warn!("cannot save the plugin state: {error}");
    }
}

/// Explicit opt-in: download only the pinned official release after the user requests installation.
#[tauri::command]
pub async fn install_migrator_plugin(state: State<'_, AppState>) -> CommandResult<()> {
    let _guard = CHECK_LOCK.lock().await;
    let entry = entry(MIGRATOR_ID)?;
    plugins::install_pinned(&update::http_client(), &state.paths, &entry.plugin, LAUNCHER_VERSION, &entry.bundled()).await?;
    let mut records = plugins::load_states(&state.paths);
    records.entry(MIGRATOR_ID.to_owned()).or_default().enabled = true;
    plugins::save_states(&state.paths, &records)?;
    Ok(())
}

#[tauri::command]
pub async fn set_migrator_plugin_enabled(state: State<'_, AppState>, enabled: bool) -> CommandResult<()> {
    let _guard = CHECK_LOCK.lock().await;
    if enabled && resolve(&state, entry(MIGRATOR_ID)?).0.source != Source::Installed {
        return Err(AppError::new("install the verified plugin before enabling it"));
    }
    let mut records = plugins::load_states(&state.paths);
    records.entry(MIGRATOR_ID.to_owned()).or_default().enabled = enabled;
    plugins::save_states(&state.paths, &records)?;
    Ok(())
}

/// The version and the jar of the overlay agent to launch: the installed release when it is valid and
/// not older than the baseline, else the baseline embedded in the binary.
pub fn overlay_jar(state: &AppState) -> k0t1k_core::Result<(String, Vec<u8>)> {
    let entry = entry(OVERLAY_ID).map_err(|error| k0t1k_core::Error::Other(error.to_string()))?;
    let (resolved, _) = resolve(state, entry);
    let jar = match &resolved.installed {
        Some(installed) => installed.read_file(OVERLAY_JAR)?,
        None => BUNDLED_OVERLAY_JAR.to_vec(),
    };
    Ok((resolved.version, jar))
}

/// A file of the installed copy of a plugin (checked against the signed manifest again). The bundled
/// copy is read by the UI from its own assets.
#[tauri::command]
pub async fn read_plugin_file(state: State<'_, AppState>, id: String, version: String, name: String) -> CommandResult<Response> {
    let entry = entry(&id)?;
    let state = state.inner().clone();
    let bytes = blocking(move || {
        let (resolved, _) = resolve(&state, entry);
        if entry.plugin.id == MIGRATOR_ID && !plugins::load_states(&state.paths).get(MIGRATOR_ID).is_some_and(|record| record.enabled) {
            return Err(k0t1k_core::Error::Other("plugin is disabled".to_owned()));
        }
        match resolved.installed {
            Some(installed) if resolved.version == version => installed.read_file(&name),
            _ => Err(k0t1k_core::Error::Other(format!("version {version} of {} is not the installed one", entry.plugin.id))),
        }
    })
    .await?;
    Ok(Response::new(bytes))
}

// ---- files for the plugins ----

fn jar_names(game_dir: &std::path::Path) -> std::io::Result<Vec<String>> {
    let folder = game_dir.join(ResourceKind::Mod.folder());
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        if entry.file_type()?.is_file() && (lower.ends_with(".jar") || lower.ends_with(".jar.disabled")) {
            names.push(name);
        }
    }
    names.sort_by_key(|name| name.to_lowercase());
    Ok(names)
}

/// The cached result of one jar without the report, for badges.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanBrief {
    verdict: String,
    risk_score: Option<u64>,
    summary: String,
    scanned_at: DateTime<Utc>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JarScan {
    file_name: String,
    enabled: bool,
    size: u64,
    sha1: String,
    /// Present when this jar was scanned by the running version of the plugin.
    scan: Option<ScanBrief>,
}

fn brief(entry: &ScanEntry) -> Option<ScanBrief> {
    let report = entry.result.get("report")?;
    Some(ScanBrief {
        verdict: report.get("verdict")?.as_str()?.to_owned(),
        risk_score: report.get("risk_score").and_then(Value::as_u64),
        summary: entry.result.get("summary").and_then(Value::as_str).unwrap_or_default().to_owned(),
        scanned_at: entry.scanned_at,
    })
}

/// Serialises writes of `ratscan.json` (scans of several jars finish concurrently).
static CACHE_LOCK: Mutex<()> = Mutex::new(());

/// Every jar of the instance (enabled and disabled) with its SHA-1 and its cached scan result.
#[tauri::command]
pub async fn ratscan_status(state: State<'_, AppState>, instance_id: String) -> CommandResult<Vec<JarScan>> {
    let instance = instance_of(&state, &instance_id).await?;
    let (game_dir, instance_dir) = (instance.game_dir(&state.paths), instance.dir(&state.paths));
    let state = state.inner().clone();
    blocking(move || {
        let version = resolve(&state, entry("ratscan").expect("ratscan is known")).0.version;
        let cache = scancache::load(&instance_dir);
        let mut jars = Vec::new();
        for name in jar_names(&game_dir).map_err(|error| k0t1k_core::Error::Other(error.to_string()))? {
            let path = game_dir.join(ResourceKind::Mod.folder()).join(&name);
            let sha1 = match scancache::sha1_of(&path) {
                Ok(sha1) => sha1,
                // A file that vanished or is locked is skipped; the next status call sees it again.
                Err(error) => {
                    tracing::warn!("cannot hash {}: {error}", path.display());
                    continue;
                }
            };
            let scan = cache.get(&sha1).filter(|entry| entry.plugin_version == version).and_then(brief);
            let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            jars.push(JarScan { enabled: !name.ends_with(".disabled"), file_name: name, size, sha1, scan });
        }
        Ok(jars)
    })
    .await
}

/// Saves what the plugin returned for the jar with `sha1`.
#[tauri::command]
pub async fn ratscan_store(state: State<'_, AppState>, instance_id: String, sha1: String, plugin_version: String, result: Value) -> CommandResult<()> {
    if sha1.len() != 40 || !sha1.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AppError::new("bad SHA-1"));
    }
    if result.pointer("/report/verdict").and_then(Value::as_str).is_none() {
        return Err(AppError::new("the scan result has no verdict"));
    }
    let instance_dir = instance_of(&state, &instance_id).await?.dir(&state.paths);
    let entry = ScanEntry { plugin_version, scanned_at: Utc::now(), result };
    blocking(move || {
        let _guard = CACHE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        scancache::store(&instance_dir, &sha1.to_ascii_lowercase(), entry)
    })
    .await
}

/// The full `{summary, report}` of the jar with `sha1`, for the details panel.
#[tauri::command]
pub async fn ratscan_report(state: State<'_, AppState>, instance_id: String, sha1: String) -> CommandResult<Option<Value>> {
    let instance_dir = instance_of(&state, &instance_id).await?.dir(&state.paths);
    blocking(move || Ok(scancache::load(&instance_dir).remove(&sha1.to_ascii_lowercase()).map(|entry| entry.result))).await
}

/// The bytes of a mod jar or a resource pack for a plugin (binary IPC, no JSON array of numbers).
#[tauri::command]
pub async fn read_resource_file(state: State<'_, AppState>, instance_id: String, kind: ResourceKind, file_name: String) -> CommandResult<Response> {
    let game_dir = instance_of(&state, &instance_id).await?.game_dir(&state.paths);
    let bytes = blocking(move || core_content::read_resource(&game_dir, kind, &file_name, MAX_READ_BYTES)).await?;
    Ok(Response::new(bytes))
}

/// Arguments of [`save_resource_file`]; they travel in a header because the body is the file.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveArgs {
    instance_id: String,
    kind: ResourceKind,
    file_name: String,
}

/// Saves the raw request body as a new file of the resource folder (never replacing a file) and
/// returns the name used. The `x-args` header is the base64 of the JSON [`SaveArgs`].
#[tauri::command]
pub async fn save_resource_file(state: State<'_, AppState>, request: Request<'_>) -> CommandResult<String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err(AppError::new("the file must be sent as raw bytes"));
    };
    let header = request.headers().get("x-args").ok_or_else(|| AppError::new("missing arguments"))?;
    let args: SaveArgs = STANDARD
        .decode(header.as_bytes())
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .ok_or_else(|| AppError::new("bad arguments"))?;
    let folder = shared_resource_folder(args.kind);
    let _shared_edit = if folder.is_some() { Some(SHARED_FILES_EDIT.lock().await) } else { None };
    let instance = instance_of(&state, &args.instance_id).await?;
    let paths = state.paths.clone();
    let bytes = bytes.clone();
    blocking(move || {
        let name = core_content::write_resource_new(&instance.game_dir(&paths), args.kind, &args.file_name, &bytes)?;
        if let Some(folder) = folder {
            k0t1k_core::instance::provenance::record_shared_files(&paths, &instance, folder, [name.as_str()])?;
        }
        Ok(name)
    }).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackCompat {
    file_name: String,
    /// Releases the pack declares, like `1.20-1.20.1`; `None` when it has no readable `pack.mcmeta`.
    made_for: Option<String>,
    /// The pack's declared formats do not include the instance's Minecraft version.
    mismatch: bool,
}

/// For every zip or folder resource pack of the instance: the releases it was made for and whether that
/// differs from the instance's Minecraft version. Unreadable zips are left out.
#[tauri::command]
pub async fn resourcepack_compat(state: State<'_, AppState>, instance_id: String) -> CommandResult<Vec<PackCompat>> {
    let instance = instance_of(&state, &instance_id).await?;
    let game_dir = instance.game_dir(&state.paths);
    let version = instance.components.iter().find(|component| component.uid == MINECRAFT_UID).map(|component| component.version.clone());
    blocking(move || {
        let wanted = version.as_deref().and_then(packformat::format_of_version);
        let folder: PathBuf = game_dir.join(ResourceKind::ResourcePack.folder());
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(k0t1k_core::Error::Other(format!("cannot read {}: {error}", folder.display()))),
        };
        let mut packs = HashMap::new();
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let lower = file_name.to_ascii_lowercase();
            let path = entry.path();
            let range = if path.is_dir() {
                core_content::folder_declared_range(&path)
            } else if lower.ends_with(".zip") || lower.ends_with(".zip.disabled") {
                match std::fs::File::open(&path).at(&path).and_then(packformat::zip_declared_range) {
                    Ok(range) => range,
                    Err(error) => {
                        tracing::warn!("cannot read the pack format of {}: {error}", path.display());
                        continue;
                    }
                }
            } else {
                continue;
            };
            let mismatch = matches!((range, wanted), (Some((min, max)), Some(wanted)) if wanted < min || wanted > max);
            packs.insert(file_name.clone(), PackCompat { file_name, made_for: range.map(packformat::releases_label), mismatch });
        }
        Ok(packs.into_values().collect())
    })
    .await
}

/// Mod jars that do not fit the instance: another Minecraft version or loader (by the jar's own descriptor,
/// else by Modrinth's data for the file, else by an explicit version in the file name), or a required mod
/// that is not installed. Jars that state nothing, or something not understood, are left out.
#[tauri::command]
pub async fn mod_compat(state: State<'_, AppState>, instance_id: String) -> CommandResult<Vec<ModCompat>> {
    let instance = instance_of(&state, &instance_id).await?;
    let (game_dir, instance_dir) = (instance.game_dir(&state.paths), instance.dir(&state.paths));
    let Some(minecraft) = modcompat::minecraft_of_components(&instance.components) else {
        return Ok(Vec::new());
    };
    let loader = modcompat::loader_of_components(&instance.components);
    Ok(modcompat::check_mods(&state.clients.modrinth, &game_dir, &instance_dir, minecraft, loader).await?)
}

/// The same check for jars about to be added, together with the jars already installed.
#[tauri::command]
pub async fn mod_compat_files(state: State<'_, AppState>, instance_id: String, paths: Vec<PathBuf>) -> CommandResult<Vec<ModCompat>> {
    let instance = instance_of(&state, &instance_id).await?;
    let (game_dir, instance_dir) = (instance.game_dir(&state.paths), instance.dir(&state.paths));
    let Some(minecraft) = modcompat::minecraft_of_components(&instance.components) else {
        return Ok(Vec::new());
    };
    let loader = modcompat::loader_of_components(&instance.components);
    Ok(modcompat::check_new_jars(&state.clients.modrinth, &game_dir, &instance_dir, paths, minecraft, loader).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_baselines_match_their_manifests() {
        for entry in &ENTRIES {
            let manifest = entry.bundled();
            assert_eq!(manifest.id, entry.plugin.id);
            assert_eq!(manifest.api, plugins::API);
            if entry.plugin.id == MIGRATOR_ID {
                assert_eq!(manifest.version, "1.0.0");
                assert_eq!(manifest.files.len(), 2);
                continue; // This baseline pins a remote release; no binaries are bundled.
            }
            for name in manifest.files.keys() {
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(entry.bundled_dir).join(name);
                let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
                plugins::verify_file(&manifest, name, &bytes).unwrap();
            }
        }
    }
}
