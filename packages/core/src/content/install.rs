//! Installing a project version into an instance (with its required dependencies) and checking
//! installed resources for updates.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use super::modcompat::{self, Descriptor, Provided};

use futures::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};

use super::modrinth::HashAlgorithm;
use super::murmur2;
use super::packwiz::{self, PwMod};
use super::{Clients, DependencyKind, Loader, Platform, Project, ProjectVersion, ResourceKind, VersionFile};
use crate::download::{Checksum, download_checked, sha1_file};
use crate::error::{Error, IoContext, Result};
use crate::progress::{ProgressEvent, ProgressFn};

/// Prism stops following dependency chains at this depth.
const MAX_DEPENDENCY_DEPTH: usize = 20;
const PARALLEL_UPDATE_LOOKUPS: usize = 8;
const PARALLEL_LOCAL_DEPENDENCY_LOOKUPS: usize = 8;

/// Fabric to Quilt replacements `(platform, fabric project id, quilt project id)`; Quilt runs Fabric
/// mods, so the Fabric project is the fallback when the Quilt one has no matching version.
const QUILT_OVERRIDES: [(Platform, &str, &str); 4] = [
    (Platform::Modrinth, "P7dR8mSH", "qvIfYCYJ"),
    (Platform::Modrinth, "Ha28R6CL", "lwVhp9o5"),
    (Platform::CurseForge, "306612", "634179"),
    (Platform::CurseForge, "308769", "720410"),
];

/// The instance a resource is installed into.
#[derive(Debug, Clone)]
pub struct InstallContext {
    pub game_dir: PathBuf,
    pub game_version: String,
    /// Loaders the instance accepts, preferred first (a Quilt instance usually lists Quilt and Fabric).
    /// Only applied to mods; other resource kinds are not loader-specific.
    pub loaders: Vec<Loader>,
}

impl InstallContext {
    fn loaders_for(&self, kind: ResourceKind) -> &[Loader] {
        match kind {
            ResourceKind::Mod => &self.loaders,
            _ => &[],
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledResource {
    pub platform: Platform,
    pub project_id: String,
    pub name: String,
    pub file_name: String,
    pub is_dependency: bool,
}

/// A file the author does not allow third parties to download; the user has to fetch it from
/// `download_page` and drop it into `target_path`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockedFile {
    pub platform: Platform,
    pub project_id: String,
    pub name: String,
    pub file_name: String,
    /// Path relative to the game dir, e.g. `mods/example.jar`.
    pub target_path: String,
    pub download_page: Option<String>,
    pub sha1: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallReport {
    pub installed: Vec<InstalledResource>,
    pub blocked: Vec<BlockedFile>,
    /// Unresolved catalog dependencies (`platform:project id`) or descriptor mod IDs.
    pub unresolved_dependencies: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AvailableUpdate {
    /// Current file name (without `.disabled`).
    pub file_name: String,
    pub name: String,
    pub current_version: String,
    pub latest: ProjectVersion,
}

/// Replaces characters Windows forbids in file names; the result must stay a plain name.
fn sanitize_file_name(name: &str) -> Result<String> {
    let clean: String = name
        .chars()
        .filter(|c| !c.is_control() && !"\\/:*?\"<>|".contains(*c))
        .collect();
    if clean.is_empty() || clean == "." || clean == ".." {
        return Err(Error::Other(format!("{name:?} is not a usable file name")));
    }
    Ok(clean)
}

pub(super) fn checksum_of(file: &VersionFile) -> Option<Checksum> {
    match (&file.hashes.sha512, &file.hashes.sha1) {
        (Some(hash), _) => Some(Checksum::Sha512(hash.to_ascii_lowercase())),
        (None, Some(hash)) => Some(Checksum::Sha1(hash.to_ascii_lowercase())),
        (None, None) => None,
    }
}

/// Installs `version` and, recursively, its required dependencies that are not installed yet.
/// A file without a download URL is returned in `blocked` instead of failing the install.
/// Installing a newer version of an installed project replaces its old file.
pub async fn install_version(
    clients: &Clients,
    ctx: &InstallContext,
    kind: ResourceKind,
    version: &ProjectVersion,
    progress: &ProgressFn,
) -> Result<InstallReport> {
    let mut report = InstallReport::default();
    let mut handled: HashSet<(Platform, String)> =
        HashSet::from([(version.platform, version.project_id.clone())]);
    let mut queue = VecDeque::from([(version.clone(), kind, 0_usize)]);

    while let Some((version, kind, depth)) = queue.pop_front() {
        install_one(
            clients,
            ctx,
            kind,
            &version,
            depth > 0,
            &mut report,
            progress,
        )
        .await?;
        if depth >= MAX_DEPENDENCY_DEPTH {
            continue;
        }
        for dependency in version
            .dependencies
            .iter()
            .filter(|d| d.kind == DependencyKind::Required)
        {
            let platform = version.platform;
            // Only Modrinth dependencies can pin a version.
            let pinned_id = dependency
                .version_id
                .as_deref()
                .filter(|_| platform == Platform::Modrinth);
            let project_id = match (&dependency.project_id, pinned_id) {
                (Some(project_id), _) => project_id.clone(),
                (None, Some(version_id)) => clients.modrinth.version(version_id).await?.project_id,
                (None, None) => continue,
            };
            if !handled.insert((platform, project_id.clone())) {
                continue;
            }
            // A dependency goes into the folder of its own project type, not its parent's.
            let dependency_kind = clients.project(platform, &project_id).await?.kind;
            let Some(dependency_kind) = dependency_kind.filter(|dependency_kind| can_depend_on(kind, *dependency_kind)) else {
                report.unresolved_dependencies.push(format!("{platform:?}:{project_id}"));
                continue;
            };
            if is_installed(ctx, dependency_kind, platform, &project_id)? {
                continue;
            }
            let resolved = match pinned_id {
                Some(version_id) => Some(clients.modrinth.version(version_id).await?),
                None => latest_compatible(clients, ctx, dependency_kind, platform, &project_id).await?,
            };
            match resolved {
                Some(dependency_version) => {
                    handled.insert((platform, dependency_version.project_id.clone()));
                    queue.push_back((dependency_version, dependency_kind, depth + 1));
                }
                None => report
                    .unresolved_dependencies
                    .push(format!("{platform:?}:{project_id}")),
            }
        }
    }
    Ok(report)
}

// Local mod IDs are not catalog project IDs. Catalog results are only candidates until their
// downloaded descriptors prove that they satisfy every parent's requirements.
const FABRIC_API_PROJECT: &str = "P7dR8mSH";
const LOCAL_DEPENDENCY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);
const DEPENDENCY_DOWNLOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(25);
const MAX_LOCAL_DEPENDENCY_INSTALLS: usize = 24;
const MAX_LOCAL_DEPENDENCY_DOWNLOADS: usize = 48;
const MAX_LOCAL_DEPENDENCY_LOOKUPS: usize = 32;
const MAX_LOCAL_DEPENDENCY_PROJECTS: usize = 12;
const MAX_LOCAL_DEPENDENCY_VERSIONS: usize = 8;

type ModRequirements = BTreeMap<String, Vec<(Loader, Vec<String>)>>;

struct DependencyJar {
    path: PathBuf,
    enabled: bool,
    descriptors: Vec<Descriptor>,
}

struct ModDependencyState {
    jars: Vec<DependencyJar>,
    requirements: ModRequirements,
    /// Includes disabled and other-loader providers: do not repair those IDs by replacing them.
    protected: HashSet<String>,
    /// Providers that cannot coexist with a bundled Fabric module of the same ID.
    exclusive: HashSet<String>,
    missing: Vec<String>,
}

fn dependency_descriptor(descriptors: &[Descriptor], loader: Loader) -> Option<&Descriptor> {
    descriptors
        .iter()
        .find(|descriptor| descriptor.loader == loader)
        .or_else(|| {
            descriptors
                .iter()
                .find(|descriptor| modcompat::accepts(loader, descriptor.loader))
        })
}

fn provides_requirement(provided: &Provided, constraints: &[(Loader, Vec<String>)]) -> bool {
    constraints.iter().all(|(loader, alternatives)| {
        alternatives.is_empty()
            || provided.version.as_deref().is_some_and(|version| {
                modcompat::satisfies(*loader, alternatives, version) == Some(true)
            })
    })
}

fn dependency_state(
    game_dir: &Path,
    incoming: &[PathBuf],
    loader: Loader,
) -> Result<ModDependencyState> {
    let folder = game_dir.join(ResourceKind::Mod.folder());
    let mut paths = match std::fs::read_dir(&folder) {
        Ok(entries) => entries
            .map(|entry| entry.map(|entry| entry.path()).at(&folder))
            .collect::<Result<Vec<_>>>()?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error).at(&folder),
    };
    paths.extend_from_slice(incoming);
    paths.sort();
    paths.dedup();
    let mut jars = Vec::new();
    for path in paths {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !(name.ends_with(".jar") || name.ends_with(".jar.disabled")) {
            continue;
        }
        if !std::fs::metadata(&path).at(&path)?.is_file() {
            continue;
        }
        let descriptors = modcompat::descriptors_of_jar(std::fs::File::open(&path).at(&path)?)?;
        jars.push(DependencyJar {
            path,
            enabled: !name.ends_with(".disabled"),
            descriptors,
        });
    }
    Ok(dependency_state_of(jars, loader))
}

async fn scan_mod_dependencies(
    ctx: &InstallContext,
    incoming: &[PathBuf],
    loader: Loader,
) -> Result<ModDependencyState> {
    let (game_dir, incoming) = (ctx.game_dir.clone(), incoming.to_vec());
    tokio::task::spawn_blocking(move || dependency_state(&game_dir, &incoming, loader))
        .await
        .map_err(|error| Error::Other(error.to_string()))?
}

fn dependency_state_of(jars: Vec<DependencyJar>, loader: Loader) -> ModDependencyState {
    let mut requirements: ModRequirements = BTreeMap::new();
    let mut protected = HashSet::new();
    let mut exclusive = HashSet::new();
    let mut providers: HashMap<String, Vec<Provided>> = HashMap::new();
    for jar in &jars {
        let active = jar.enabled.then(|| dependency_descriptor(&jar.descriptors, loader)).flatten();
        for descriptor in &jar.descriptors {
            let active_fabric = descriptor.loader == Loader::Fabric
                && active.is_some_and(|active| std::ptr::eq(active, descriptor));
            for provided in &descriptor.provides {
                let id = provided.id.to_ascii_lowercase();
                protected.insert(id.clone());
                if !active_fabric || !provided.nested {
                    exclusive.insert(id);
                }
            }
        }
        let Some(descriptor) = active else { continue };
        for provided in &descriptor.provides {
            providers
                .entry(provided.id.to_ascii_lowercase())
                .or_default()
                .push(provided.clone());
        }
        for requirement in &descriptor.requires {
            let id = requirement.id.to_ascii_lowercase();
            if !modcompat::PLATFORM_IDS.contains(&id.as_str()) {
                requirements
                    .entry(id)
                    .or_default()
                    .push((descriptor.loader, requirement.versions.clone()));
            }
        }
    }
    let missing = requirements
        .iter()
        .filter_map(|(id, constraints)| {
            let satisfied = providers.get(id).is_some_and(|versions| {
                versions
                    .iter()
                    .any(|provided| provides_requirement(provided, constraints))
            });
            (!satisfied).then(|| id.clone())
        })
        .collect();
    ModDependencyState {
        jars,
        requirements,
        protected,
        exclusive,
        missing,
    }
}

fn valid_dependency_candidate(
    descriptors: &[Descriptor],
    state: &ModDependencyState,
    id: &str,
    ctx: &InstallContext,
) -> bool {
    let Some(loader) = ctx.loaders.first().copied() else {
        return false;
    };
    let Some(descriptor) = dependency_descriptor(descriptors, loader) else {
        return false;
    };
    if !descriptor.minecraft.is_empty()
        && !descriptor.minecraft.iter().any(|spec| {
            modcompat::matches_spec(descriptor.loader, spec, &ctx.game_version) == Some(true)
        })
    {
        return false;
    }
    descriptor
        .provides
        .iter()
        .any(|provided| provided.id.eq_ignore_ascii_case(id))
        && descriptor.provides.iter().all(|provided| {
            let provided_id = provided.id.to_ascii_lowercase();
            // Fabric Loader resolves competing bundled module versions itself. Standalone,
            // disabled, and incompatible mods must still never be replaced or shadowed.
            (!state.protected.contains(&provided_id)
                || descriptor.loader == Loader::Fabric && provided.nested && !state.exclusive.contains(&provided_id))
                && state
                    .requirements
                    .get(&provided_id)
                    .is_none_or(|constraints| provides_requirement(provided, constraints))
        })
}

fn dependency_url_allowed(value: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(value) else {
        return false;
    };
    if url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    if url.scheme() == "https" {
        return true;
    }
    // Local HTTP fixtures exercise the real downloader without weakening release builds.
    #[cfg(test)]
    if url.scheme() == "http"
        && url
            .host_str()
            .and_then(|host| host.parse::<std::net::IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback())
    {
        return true;
    }
    false
}

fn dependency_filename(file: &VersionFile) -> Option<String> {
    let name = sanitize_file_name(&file.filename).ok()?;
    (name == file.filename && !name.starts_with('.') && name.to_ascii_lowercase().ends_with(".jar"))
        .then_some(name)
}

fn dependency_destination_available(
    game_dir: &Path,
    incoming: &[PathBuf],
    name: &str,
) -> Result<bool> {
    let collides = |path: &Path| {
        let existing = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        existing
            .strip_suffix(".disabled")
            .unwrap_or(&existing)
            .eq_ignore_ascii_case(name)
    };
    if incoming.iter().any(|path| collides(path)) {
        return Ok(false);
    }
    let folder = game_dir.join(ResourceKind::Mod.folder());
    match std::fs::read_dir(&folder) {
        Ok(entries) => {
            for entry in entries {
                if collides(&entry.at(&folder)?.path()) {
                    return Ok(false);
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).at(&folder),
    }
    Ok(true)
}

fn place_dependency_file(source: &Path, destination: &Path) -> Result<bool> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).at(parent)?;
    }
    match std::fs::hard_link(source, destination) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error).at(destination),
    }
}

/// Same-volume staging keeps validated jars outside `mods`, and permits atomic, no-clobber linking.
struct DependencyStaging(PathBuf);

impl DependencyStaging {
    fn new(game_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(game_dir).at(game_dir)?;
        let path = game_dir.join(format!(".mod-dependency-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).at(&path)?;
        Ok(Self(path))
    }
}

impl Drop for DependencyStaging {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!(
                "cannot remove dependency staging directory {}: {error}",
                self.0.display()
            );
        }
    }
}

fn dependency_aliases(id: &str) -> Vec<String> {
    let mut aliases = Vec::new();
    if id == "fabric"
        || id == "fabric_api"
        || id.starts_with("fabric-")
        || id.starts_with("fabric_")
    {
        aliases.push("fabric-api".to_owned());
    }
    if id == "architectury" {
        aliases.push("architectury-api".to_owned());
    }
    if id == "forgeconfigapiport" {
        aliases.push("forge-config-api-port".to_owned());
    }
    aliases.push(id.replace('_', "-"));
    aliases.push(id.to_owned());
    aliases.retain(|alias| {
        !alias.is_empty()
            && alias
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    });
    aliases.dedup();
    aliases
}

fn is_catalog_not_found(error: &Error) -> bool {
    matches!(error, Error::Http { source, .. } if source.status() == Some(reqwest::StatusCode::NOT_FOUND))
}

/// Installs only absent descriptor dependencies; never updates, replaces or enables a user's mod.
/// `incoming` are inspected together with installed jars but are not copied into the instance.
/// Modrinth is the candidate source; unknown or unsupported dependencies remain mod IDs in the report.
/// Success is determined by a fresh descriptor scan, including transitive requirements.
/// Network, checksum and I/O errors are returned, not converted into a misleading success report.
pub async fn install_missing_mod_dependencies(
    clients: &Clients,
    ctx: &InstallContext,
    incoming: &[PathBuf],
    progress: &ProgressFn,
) -> Result<InstallReport> {
    tokio::time::timeout(LOCAL_DEPENDENCY_TIMEOUT, repair_dependencies(clients, ctx, incoming, progress))
        .await
        .map_err(|_| Error::Other(crate::i18n::tr(
            "Dependency installation timed out. Check your connection or install the missing mods from the catalog.",
            "Не удалось закончить установку зависимостей вовремя. Проверьте сеть или установите недостающие моды через каталог.",
        ).to_owned()))?
}

async fn repair_dependencies(
    clients: &Clients,
    ctx: &InstallContext,
    incoming: &[PathBuf],
    progress: &ProgressFn,
) -> Result<InstallReport> {
    let mut report = InstallReport::default();
    let Some(loader) = ctx.loaders.first().copied() else {
        report
            .unresolved_dependencies
            .push("mod-loader (no enabled mod loader)".to_owned());
        return Ok(report);
    };
    let mut parents: Option<Vec<ProjectVersion>> = None;
    let mut attempted = HashSet::new();
    let mut version_cache = HashMap::new();
    let mut downloads = 0;
    let mut lookups = 0;
    loop {
        progress(ProgressEvent {
            task: "dependencies".to_owned(),
            stage: if report.installed.is_empty() {
                crate::i18n::tr("Checking dependency files", "Проверка файлов зависимостей")
            } else {
                crate::i18n::tr("Final dependency check", "Итоговая проверка зависимостей")
            }.to_owned(),
            done: 0,
            total: 0,
        });
        let state = scan_mod_dependencies(ctx, incoming, loader).await?;
        if state.missing.is_empty()
            || report.installed.len() >= MAX_LOCAL_DEPENDENCY_INSTALLS
            || downloads >= MAX_LOCAL_DEPENDENCY_DOWNLOADS
            || lookups >= MAX_LOCAL_DEPENDENCY_LOOKUPS
        {
            report.unresolved_dependencies = state.missing;
            return Ok(report);
        }
        // Wrong-version, disabled and other-loader providers are intentionally left to the user.
        let absent: Vec<_> = state
            .missing
            .iter()
            .filter(|id| !state.protected.contains(*id))
            .cloned()
            .collect();
        if absent.is_empty() {
            report.unresolved_dependencies = state.missing;
            return Ok(report);
        }
        if parents.is_none() {
            let mut hashes = Vec::new();
            for jar in state.jars.iter().filter(|jar| jar.enabled) {
                hashes.push(sha1_file(&jar.path).await?);
            }
            let mut known: Vec<_> = clients
                .modrinth
                .versions_by_hashes(&hashes, HashAlgorithm::Sha1)
                .await?
                .into_values()
                .collect();
            known.sort_by(|a, b| {
                a.project_id
                    .cmp(&b.project_id)
                    .then_with(|| a.id.cmp(&b.id))
            });
            parents = Some(known);
        }
        let mut installed = None;
        for id in absent {
            if lookups >= MAX_LOCAL_DEPENDENCY_LOOKUPS {
                break;
            }
            lookups += 1;
            progress(ProgressEvent {
                task: format!("dependency:{id}"),
                stage: crate::i18n::tr("Searching for dependencies", "Поиск зависимостей").to_owned(),
                done: 0,
                total: 0,
            });
            let candidates = local_dependency_candidates(
                clients,
                ctx,
                parents.as_deref().unwrap_or_default(),
                &id,
                &mut version_cache,
            )
            .await?;
            for version in candidates {
                if downloads >= MAX_LOCAL_DEPENDENCY_DOWNLOADS {
                    break;
                }
                if !attempted.insert((id.clone(), version.id.clone())) {
                    continue;
                }
                let Some(file) = version.install_file() else {
                    continue;
                };
                let (Some(url), Some(checksum), Some(name)) =
                    (&file.url, checksum_of(file), dependency_filename(file))
                else {
                    continue;
                };
                if !dependency_url_allowed(url)
                    || !dependency_destination_available(&ctx.game_dir, incoming, &name)?
                {
                    continue;
                }
                if packwiz::find_by_project(
                    &packwiz::index_dir(&ctx.game_dir, ResourceKind::Mod),
                    version.platform,
                    &version.project_id,
                )?
                .is_some()
                {
                    continue;
                }
                let project = match clients.modrinth.project(&version.project_id).await {
                    Ok(project) => project,
                    Err(error) if is_catalog_not_found(&error) => continue,
                    Err(error) => return Err(error),
                };
                if project.kind != Some(ResourceKind::Mod) {
                    continue;
                }
                let staging = DependencyStaging::new(&ctx.game_dir)?;
                let path = staging.0.join("candidate.jar");
                progress(ProgressEvent {
                    task: format!("dependency:{id}"),
                    stage: crate::tr_fmt!("Downloading dependency: {name}", "Скачивание зависимости: {name}"),
                    done: 0,
                    total: 0,
                });
                downloads += 1;
                tokio::time::timeout(DEPENDENCY_DOWNLOAD_TIMEOUT, download_checked(&clients.http, url, &path, Some(&checksum)))
                    .await
                    .map_err(|_| Error::Other(crate::tr_fmt!(
                        "Download timed out: {name}. Check your connection and try again.",
                        "Не удалось скачать {name} вовремя. Проверьте сеть и повторите попытку.",
                    )))??;
                progress(ProgressEvent {
                    task: format!("dependency:{id}"),
                    stage: crate::i18n::tr("Checking downloaded dependency", "Проверка скачанной зависимости").to_owned(),
                    done: 0,
                    total: 0,
                });
                let candidate = path.clone();
                let descriptors = tokio::task::spawn_blocking(move || {
                    modcompat::descriptors_of_jar(std::fs::File::open(&candidate).at(&candidate)?)
                })
                .await
                .map_err(|error| Error::Other(error.to_string()))??;
                // Re-read user files after the network work, so newly added providers are protected too.
                let current = scan_mod_dependencies(ctx, incoming, loader).await?;
                if !valid_dependency_candidate(&descriptors, &current, &id, ctx)
                    || !dependency_destination_available(&ctx.game_dir, incoming, &name)?
                {
                    continue;
                }
                let destination = ctx.game_dir.join(ResourceKind::Mod.folder()).join(&name);
                if !place_dependency_file(&path, &destination)? {
                    continue;
                }
                let mut index = PwMod::new(&project, &version, file, false)?;
                index.filename = name.clone();
                packwiz::write_new(
                    &packwiz::index_dir(&ctx.game_dir, ResourceKind::Mod),
                    &format!("dependency-{}", uuid::Uuid::new_v4()),
                    &index,
                )?;
                report.installed.push(InstalledResource {
                    platform: version.platform,
                    project_id: version.project_id.clone(),
                    name: project.title,
                    file_name: name,
                    is_dependency: true,
                });
                installed = Some(version);
                break;
            }
            if installed.is_some() || downloads >= MAX_LOCAL_DEPENDENCY_DOWNLOADS {
                break;
            }
        }
        match installed {
            Some(version) => parents.get_or_insert_default().push(version),
            None => {
                // Do not assume the attempted downloads worked: report the current requirements.
                progress(ProgressEvent {
                    task: "dependencies".to_owned(),
                    stage: crate::i18n::tr("Final dependency check", "Итоговая проверка зависимостей").to_owned(),
                    done: 0,
                    total: 0,
                });
                report.unresolved_dependencies =
                    scan_mod_dependencies(ctx, incoming, loader).await?.missing;
                return Ok(report);
            }
        }
    }
}

async fn local_dependency_candidates(
    clients: &Clients,
    ctx: &InstallContext,
    parents: &[ProjectVersion],
    id: &str,
    version_cache: &mut HashMap<String, Vec<ProjectVersion>>,
) -> Result<Vec<ProjectVersion>> {
    // Catalog pins are hints about the project, but must also be respected when selecting its version.
    let mut projects: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    for dependency in parents
        .iter()
        .flat_map(|parent| &parent.dependencies)
        .filter(|dependency| dependency.kind == DependencyKind::Required)
        .take(64)
    {
        let project_id = match (&dependency.project_id, &dependency.version_id) {
            (Some(project), _) => project.clone(),
            (None, Some(version)) => match clients.modrinth.version(version).await {
                Ok(version) => version.project_id,
                Err(error) if is_catalog_not_found(&error) => continue,
                Err(error) => return Err(error),
            },
            (None, None) => continue,
        };
        let pins = projects.entry(project_id).or_default();
        if let Some(version) = &dependency.version_id {
            pins.insert(version.clone());
        }
    }
    let pins = projects;
    // These IDs explicitly name Fabric API. Do not download unrelated search results or
    // other dependencies of the parent mods just because their releases are newer.
    let exact_projects = matches!(id, "fabric" | "fabric-api" | "fabric_api")
        .then(|| candidate_ids(ctx, Platform::Modrinth, FABRIC_API_PROJECT));
    let mut project_ids = if let Some(exact) = &exact_projects {
        exact.clone()
    } else {
        let mut ids: Vec<_> = pins.keys().take(MAX_LOCAL_DEPENDENCY_PROJECTS / 2).cloned().collect();
        ids.extend(dependency_aliases(id));
        let search = clients.modrinth.search(&super::SearchQuery {
            query: id.replace('_', "-"),
            kind: ResourceKind::Mod,
            game_version: Some(ctx.game_version.clone()),
            loaders: ctx.loaders.clone(),
            categories: Vec::new(),
            sort: super::SearchSort::Relevance,
            offset: 0,
            limit: 4,
        }).await?;
        ids.extend(search.hits.into_iter().map(|hit| hit.project_id));
        ids
    };
    let mut seen = HashSet::new();
    // A parent's catalog project is not a dependency, even if a newer release renamed its mod ID.
    let parent_projects: HashSet<_> = parents
        .iter()
        .map(|parent| parent.project_id.as_str())
        .collect();
    project_ids.retain(|project| {
        !parent_projects.contains(project.as_str()) && seen.insert(project.clone())
    });
    let candidate_rank = |version: &ProjectVersion| exact_projects.as_ref().and_then(|projects| {
        projects.iter().position(|id| id == &version.project_id)
    });
    let minecraft = ctx.game_version.replace(" Pre-Release ", "-pre").replace(' ', "-");
    let mut candidates = Vec::new();
    // Only read-only catalog requests are concurrent. Dropping the stream cancels outstanding
    // requests, and buffered preserves the original project and error ordering.
    let projects: Vec<_> = project_ids
        .into_iter()
        .take(MAX_LOCAL_DEPENDENCY_PROJECTS)
        .map(|project| {
            let cached = version_cache.get(&project).cloned();
            (project, cached)
        })
        .collect();
    let mut lookups = stream::iter(projects.into_iter().map(|(project, cached)| async move {
        let result = match cached {
            Some(versions) => Ok(versions),
            None => clients
                .modrinth
                .versions(
                    &project,
                    std::slice::from_ref(&ctx.game_version),
                    &ctx.loaders,
                )
                .await,
        };
        (project, result)
    }))
    .buffered(PARALLEL_LOCAL_DEPENDENCY_LOOKUPS);
    while let Some((project, lookup)) = lookups.next().await {
        let mut versions = match lookup {
            Ok(versions) => versions,
            Err(error) if is_catalog_not_found(&error) => Vec::new(),
            Err(error) => return Err(error),
        };
        version_cache.insert(project, versions.clone());
        versions.retain(|version| {
            !parent_projects.contains(version.project_id.as_str())
                && (exact_projects.is_none() || candidate_rank(version).is_some())
                && version.game_versions.contains(&minecraft)
                && version
                    .loaders
                    .iter()
                    .any(|loader| ctx.loaders.contains(loader))
                && pins.get(&version.project_id).is_none_or(|pins| {
                    pins.is_empty() || (pins.len() == 1 && pins.contains(&version.id))
                })
        });
        versions.sort_by(|a, b| b.published.cmp(&a.published).then_with(|| a.id.cmp(&b.id)));
        candidates.extend(versions.into_iter().take(MAX_LOCAL_DEPENDENCY_VERSIONS));
    }
    candidates.sort_by(|a, b| candidate_rank(a).cmp(&candidate_rank(b))
        .then_with(|| b.published.cmp(&a.published)).then_with(|| a.id.cmp(&b.id)));
    let mut seen = HashSet::new();
    candidates.retain(|version| seen.insert(version.id.clone()));
    Ok(candidates)
}

/// Whether a required dependency of type `dependency` can be installed next to a `parent` resource.
/// Data packs are installed into a world folder, which has no `mods`, `resourcepacks` or `shaderpacks`.
fn can_depend_on(parent: ResourceKind, dependency: ResourceKind) -> bool {
    dependency == parent
        || (parent != ResourceKind::DataPack
            && matches!(dependency, ResourceKind::Mod | ResourceKind::ResourcePack | ResourceKind::ShaderPack))
}

/// True when the project or, for Fabric-to-Quilt substitutes, its replacement is already installed.
fn is_installed(
    ctx: &InstallContext,
    kind: ResourceKind,
    platform: Platform,
    project_id: &str,
) -> Result<bool> {
    let index_dir = packwiz::index_dir(&ctx.game_dir, kind);
    for id in candidate_ids(ctx, platform, project_id) {
        if packwiz::find_by_project(&index_dir, platform, &id)?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Project ids to try for a dependency, in order: the Quilt replacement (for Quilt instances), then itself.
fn candidate_ids(ctx: &InstallContext, platform: Platform, project_id: &str) -> Vec<String> {
    let quilt = QUILT_OVERRIDES
        .iter()
        .find(|(p, fabric, _)| *p == platform && *fabric == project_id)
        .filter(|_| ctx.loaders.contains(&Loader::Quilt))
        .map(|(_, _, quilt)| (*quilt).to_owned());
    quilt.into_iter().chain([project_id.to_owned()]).collect()
}

/// Newest version of a dependency for the instance, preferring the Quilt replacement when there is one.
async fn latest_compatible(
    clients: &Clients,
    ctx: &InstallContext,
    kind: ResourceKind,
    platform: Platform,
    project_id: &str,
) -> Result<Option<ProjectVersion>> {
    let ids = candidate_ids(ctx, platform, project_id);
    for (index, id) in ids.iter().enumerate() {
        let lookup = clients
            .versions(platform, id, &ctx.game_version, ctx.loaders_for(kind))
            .await;
        let versions = match lookup {
            Ok(versions) => versions,
            // A failed replacement lookup falls back to the original project; the last lookup must succeed.
            Err(_) if index + 1 < ids.len() => continue,
            Err(error) => return Err(error),
        };
        if let Some(latest) = versions
            .into_iter()
            .max_by(|a, b| a.published.cmp(&b.published))
        {
            return Ok(Some(latest));
        }
    }
    Ok(None)
}

/// Never follow a resource or index directory supplied as a symlink.
fn install_directory(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(()),
        Ok(_) => Err(Error::Other(format!(
            "{} is not a real directory",
            path.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(path).at(path)
        }
        Err(error) => Err(error).at(path),
    }
}

fn checked_index_name(name: &str) -> Result<&str> {
    if sanitize_file_name(name)? != name || name.starts_with('.') || name.ends_with(['.', ' ']) {
        return Err(Error::Other(format!("invalid indexed file name {name:?}")));
    }
    Ok(name)
}

async fn checked_previous_file(path: &Path, data: &PwMod) -> Result<bool> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).at(path),
    };
    if !metadata.file_type().is_file() {
        return Err(Error::Other(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    use sha2::{Digest, Sha256, Sha512};
    let bytes = tokio::fs::read(path).await.at(path)?;
    let actual = match data.download.hash_format.to_ascii_lowercase().as_str() {
        "sha1" => hex::encode(sha1::Sha1::digest(&bytes)),
        "sha256" => hex::encode(Sha256::digest(&bytes)),
        "sha512" => hex::encode(Sha512::digest(&bytes)),
        _ => {
            return Err(Error::Other(format!(
                "cannot verify indexed file {}",
                path.display()
            )));
        }
    };
    if !actual.eq_ignore_ascii_case(&data.download.hash) {
        return Err(Error::Other(format!(
            "indexed file {} has changed",
            path.display()
        )));
    }
    Ok(true)
}

/// Place a verified staged mod without ever replacing an existing destination.
fn place_mod_file(source: &Path, destination: &Path) -> Result<bool> {
    match std::fs::hard_link(source, destination) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) if matches!(error.kind(), std::io::ErrorKind::Unsupported | std::io::ErrorKind::CrossesDevices | std::io::ErrorKind::PermissionDenied)
            || cfg!(windows) && matches!(error.raw_os_error(), Some(1 | 50 | 1314)) => copy_mod_file(source, destination),
        Err(error) => Err(error).at(destination),
    }
}

fn copy_mod_file(source: &Path, destination: &Path) -> Result<bool> {
    let mut input = std::fs::File::open(source).at(source)?;
    let mut output = match std::fs::OpenOptions::new().write(true).create_new(true).open(destination) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => return Err(error).at(destination),
    };
    let result = std::io::copy(&mut input, &mut output).and_then(|_| output.sync_all());
    if let Err(error) = result {
        // Only unlink the file we created, never a replacement made by another process.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let (Ok(open), Ok(path)) = (output.metadata(), std::fs::symlink_metadata(destination)) {
                if path.file_type().is_file() && open.dev() == path.dev() && open.ino() == path.ino() {
                    std::fs::remove_file(destination).at(destination)?;
                }
            }
        }
        #[cfg(not(unix))]
        {
            // The path may have been replaced; leave a partial file rather than delete user data.
            tracing::warn!("could not finish copied mod {}; partial file may remain", destination.display());
        }
        return Err(error).at(destination);
    }
    Ok(true)
}

async fn install_one(
    clients: &Clients,
    ctx: &InstallContext,
    kind: ResourceKind,
    version: &ProjectVersion,
    is_dependency: bool,
    report: &mut InstallReport,
    progress: &ProgressFn,
) -> Result<()> {
    let file = version
        .install_file()
        .ok_or_else(|| Error::Other(format!("version {} has no files", version.id)))?;
    let file_name = sanitize_file_name(&file.filename)?;
    let project = clients
        .project(version.platform, &version.project_id)
        .await?;

    let Some(url) = &file.url else {
        report.blocked.push(BlockedFile {
            platform: version.platform,
            project_id: version.project_id.clone(),
            name: project.title,
            target_path: format!("{}/{file_name}", kind.folder()),
            file_name,
            download_page: file.download_page.clone(),
            sha1: file.hashes.sha1.clone(),
        });
        return Ok(());
    };

    let report_progress = |done| {
        progress(ProgressEvent {
            task: format!("install:{}", version.project_id),
            stage: format!("Installing {}", project.title),
            done,
            total: 1,
        })
    };
    report_progress(0);
    let installed_name = if kind == ResourceKind::Mod {
        install_directory(&ctx.game_dir)?;
        let folder = ctx.game_dir.join(kind.folder());
        install_directory(&folder)?;
        let index_dir = packwiz::index_dir(&ctx.game_dir, kind);
        if index_dir != folder {
            install_directory(&index_dir)?;
        }
        // packwiz indexes and the directory containing them must not redirect outside this instance.
        for entry in std::fs::read_dir(&index_dir).at(&index_dir)? {
            let entry = entry.at(&index_dir)?;
            if entry
                .file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".pw.toml")
                && !entry.file_type().at(entry.path())?.is_file()
            {
                return Err(Error::Other(format!(
                    "{} is not a regular index",
                    entry.path().display()
                )));
            }
        }
        let previous = packwiz::find_by_project(&index_dir, version.platform, &version.project_id)?;
        let mut old_files = Vec::new();
        if let Some(previous) = &previous {
            let old_name = checked_index_name(&previous.data.filename)?;
            if packwiz::list(&index_dir)?.iter().any(|entry| {
                entry.path != previous.path && entry.data.filename.eq_ignore_ascii_case(old_name)
            }) {
                return Err(Error::Other(format!(
                    "indexed file {old_name:?} is claimed by another index"
                )));
            }
            for name in [old_name.to_owned(), format!("{old_name}.disabled")] {
                let path = folder.join(name);
                if checked_previous_file(&path, &previous.data).await? {
                    old_files.push(path);
                }
            }
        }

        let mut data = PwMod::new(&project, version, file, false)?;
        // Download outside the resource directory, then link without ever replacing an existing file.
        let staging = DependencyStaging::new(&ctx.game_dir)?;
        let staged = staging.0.join("download");
        download_checked(&clients.http, url, &staged, checksum_of(file).as_ref()).await?;
        install_directory(&folder)?;
        install_directory(&index_dir)?;
        let mut installed_name = file_name.clone();
        loop {
            let mut collision = false;
            for entry in std::fs::read_dir(&folder).at(&folder)? {
                let entry = entry.at(&folder)?;
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name
                    .strip_suffix(".disabled")
                    .unwrap_or(&name)
                    .eq_ignore_ascii_case(&installed_name)
                {
                    collision = true;
                    break;
                }
            }
            if !collision && place_mod_file(&staged, &folder.join(&installed_name))? {
                break;
            }
            let original = Path::new(&file_name);
            let stem = original.file_stem().unwrap_or_default().to_string_lossy();
            let ext = original
                .extension()
                .map(|ext| format!(".{}", ext.to_string_lossy()))
                .unwrap_or_default();
            installed_name = format!("{stem}-{}{ext}", uuid::Uuid::new_v4().simple());
        }
        data.filename = installed_name.clone();
        // A fresh index name cannot replace another project's metadata, even on slug collisions.
        let slug = format!("launcher-{}", uuid::Uuid::new_v4().simple());
        let new_index = packwiz::write_new(&index_dir, &slug, &data)?;

        if let Some(previous) = previous {
            // An index or file may have changed during the download. Never remove changed data.
            install_directory(&folder)?;
            install_directory(&index_dir)?;
            let metadata = std::fs::symlink_metadata(&previous.path).at(&previous.path)?;
            if !metadata.file_type().is_file() || packwiz::read(&previous.path)? != previous.data {
                return Err(Error::Other(format!(
                    "index {} has changed",
                    previous.path.display()
                )));
            }
            if packwiz::list(&index_dir)?.iter().any(|entry| {
                entry.path != previous.path && entry.path != new_index
                    && entry.data.filename.eq_ignore_ascii_case(&previous.data.filename)
            }) {
                return Err(Error::Other(format!("indexed file {:?} is claimed by another index", previous.data.filename)));
            }
            for path in &old_files {
                if checked_previous_file(path, &previous.data).await? {
                    std::fs::remove_file(path).at(path)?;
                }
            }
            std::fs::remove_file(&previous.path).at(&previous.path)?;
        }
        installed_name
    } else {
        let destination = ctx.game_dir.join(kind.folder()).join(&file_name);
        download_checked(&clients.http, url, &destination, checksum_of(file).as_ref()).await?;
        let index_dir = packwiz::index_dir(&ctx.game_dir, kind);
        let previous = packwiz::find_by_project(&index_dir, version.platform, &version.project_id)?;
        let index_path = packwiz::write(
            &index_dir,
            &project.slug,
            &PwMod::new(&project, version, file, false)?,
        )?;
        if let Some(previous) = previous {
            let same_index = previous.path.file_name().is_some_and(|name| {
                index_path
                    .file_name()
                    .is_some_and(|new| new.eq_ignore_ascii_case(name))
            });
            if !same_index {
                std::fs::remove_file(&previous.path).at(&previous.path)?;
            }
            if previous.data.filename != file_name {
                let old = ctx
                    .game_dir
                    .join(kind.folder())
                    .join(&previous.data.filename);
                let old_disabled =
                    old.with_file_name(format!("{}.disabled", previous.data.filename));
                for path in [old, old_disabled].into_iter().filter(|path| path.exists()) {
                    std::fs::remove_file(&path).at(&path)?;
                }
            }
        }
        file_name
    };

    report_progress(1);
    report.installed.push(InstalledResource {
        platform: version.platform,
        project_id: version.project_id.clone(),
        name: project.title,
        file_name: installed_name,
        is_dependency,
    });
    Ok(())
}

/// Writes a packwiz index for hand-added files that Modrinth (SHA-1) or CurseForge (fingerprint) knows,
/// like Prism does before an update check. Returns how many were identified.
pub async fn identify_local_files(clients: &Clients, game_dir: &std::path::Path, kind: ResourceKind) -> Result<usize> {
    let index_dir = packwiz::index_dir(game_dir, kind);
    let indexed: HashSet<String> = packwiz::list(&index_dir)?.into_iter().map(|entry| entry.data.filename).collect();
    let folder = game_dir.join(kind.folder());
    let mut unknown: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&folder) {
        for entry in entries {
            let entry = entry.at(&folder)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let base = name.strip_suffix(".disabled").unwrap_or(&name).to_owned();
            let is_file = entry.file_type().at(entry.path())?.is_file();
            if is_file && !name.starts_with('.') && !base.ends_with(".pw.toml") && !indexed.contains(&base) {
                unknown.push((base, entry.path()));
            }
        }
    }
    if unknown.is_empty() {
        return Ok(0);
    }

    let mut by_sha1: HashMap<String, usize> = HashMap::new();
    for (index, (_, path)) in unknown.iter().enumerate() {
        by_sha1.insert(sha1_file(path).await?, index);
    }
    let hashes: Vec<String> = by_sha1.keys().cloned().collect();
    let versions = clients.modrinth.versions_by_hashes(&hashes, HashAlgorithm::Sha1).await?;
    let mut found: Vec<(usize, ProjectVersion, String)> = versions
        .into_iter()
        .filter_map(|(hash, version)| Some((*by_sha1.get(&hash)?, version, hash)))
        .collect();
    let mut projects = fetch_projects(clients, Platform::Modrinth, &found).await?;

    if let Some(curseforge) = &clients.curseforge {
        let matched: HashSet<usize> = found.iter().map(|(index, ..)| *index).collect();
        let mut by_fingerprint: HashMap<u32, usize> = HashMap::new();
        for (index, (_, path)) in unknown.iter().enumerate().filter(|(index, _)| !matched.contains(index)) {
            by_fingerprint.insert(murmur2::fingerprint_file(path)?, index);
        }
        let fingerprints: Vec<u32> = by_fingerprint.keys().copied().collect();
        let from_curseforge: Vec<(usize, ProjectVersion, String)> = curseforge
            .versions_by_fingerprints(&fingerprints)
            .await?
            .into_iter()
            .filter_map(|(fingerprint, version)| Some((*by_fingerprint.get(&fingerprint)?, version, String::new())))
            .collect();
        projects.extend(fetch_projects(clients, Platform::CurseForge, &from_curseforge).await?);
        found.extend(from_curseforge);
    }

    let mut identified = 0;
    for (index, version, sha1) in found {
        let (local_name, _) = &unknown[index];
        let Some(project) = projects.get(&(version.platform, version.project_id.clone())) else {
            continue;
        };
        // The file the hash matched; CurseForge versions carry a single file.
        let Some(file) = version
            .files
            .iter()
            .find(|file| sha1.is_empty() || file.hashes.sha1.as_deref() == Some(sha1.as_str()))
        else {
            continue;
        };
        let mut data = PwMod::new(project, &version, file, false)?;
        // The index must name the file as it is on disk, which may differ from the catalog's name.
        data.filename = local_name.clone();
        packwiz::write(&index_dir, &project.slug, &data)?;
        identified += 1;
    }
    Ok(identified)
}

async fn fetch_projects(
    clients: &Clients,
    platform: Platform,
    found: &[(usize, ProjectVersion, String)],
) -> Result<HashMap<(Platform, String), Project>> {
    let mut ids: Vec<String> = found.iter().map(|(_, version, _)| version.project_id.clone()).collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let projects = match (platform, &clients.curseforge) {
        (Platform::Modrinth, _) => clients.modrinth.projects(&ids).await?,
        (Platform::CurseForge, Some(curseforge)) => curseforge.projects(&ids).await?,
        (Platform::CurseForge, None) => Vec::new(),
    };
    Ok(projects.into_iter().map(|project| ((platform, project.id.clone()), project)).collect())
}

/// Drops mis-filed index entries ([`packwiz::remove_misfiled`]), runs [`identify_local_files`], then checks every installed resource of `kind` that has a packwiz index
/// (and no update lock) for a newer version. Modrinth entries are checked in one batch per hash type,
/// CurseForge ones per project. CurseForge entries are skipped when `clients` has no CurseForge client.
pub async fn check_updates(
    clients: &Clients,
    ctx: &InstallContext,
    kind: ResourceKind,
) -> Result<Vec<AvailableUpdate>> {
    packwiz::remove_misfiled(&ctx.game_dir, kind)?;
    identify_local_files(clients, &ctx.game_dir, kind).await?;
    let entries = packwiz::list(&packwiz::index_dir(&ctx.game_dir, kind))?;
    let loaders = ctx.loaders_for(kind);
    let game_versions = [ctx.game_version.clone()];
    let mut updates = Vec::new();

    let mut by_algorithm: HashMap<bool, Vec<&packwiz::IndexEntry>> = HashMap::new();
    let mut curseforge_entries = Vec::new();
    for entry in entries.iter().filter(|entry| !entry.data.lock_update) {
        match entry.data.origin() {
            Some((Platform::Modrinth, ..)) if !entry.data.download.hash.is_empty() => {
                by_algorithm
                    .entry(entry.data.download.hash_format == "sha512")
                    .or_default()
                    .push(entry);
            }
            Some((Platform::CurseForge, project_id, file_id)) => {
                curseforge_entries.push((entry, project_id, file_id))
            }
            _ => {}
        }
    }

    for (is_sha512, group) in by_algorithm {
        let algorithm = if is_sha512 {
            HashAlgorithm::Sha512
        } else {
            HashAlgorithm::Sha1
        };
        let hashes: Vec<String> = group
            .iter()
            .map(|entry| entry.data.download.hash.clone())
            .collect();
        let latest = clients
            .modrinth
            .latest_versions_by_hashes(&hashes, algorithm, loaders, &game_versions)
            .await?;
        for entry in group {
            let current = entry
                .data
                .origin()
                .map(|(.., version)| version)
                .unwrap_or_default();
            if let Some(version) = latest
                .get(&entry.data.download.hash)
                .filter(|version| version.id != current)
            {
                updates.push(update_of(entry, current, version.clone()));
            }
        }
    }

    if let Some(curseforge) = &clients.curseforge {
        let found: Vec<Option<AvailableUpdate>> = stream::iter(curseforge_entries)
            .map(|(entry, project_id, file_id)| async move {
                let versions = curseforge
                    .versions(&project_id, Some(&ctx.game_version), loaders)
                    .await?;
                let latest = versions
                    .into_iter()
                    .max_by(|a, b| a.published.cmp(&b.published));
                Ok::<_, Error>(
                    latest
                        .filter(|latest| latest.id != file_id)
                        .map(|latest| update_of(entry, file_id, latest)),
                )
            })
            .buffer_unordered(PARALLEL_UPDATE_LOOKUPS)
            .try_collect()
            .await?;
        updates.extend(found.into_iter().flatten());
    }

    updates.sort_by_key(|update| update.name.to_lowercase());
    Ok(updates)
}

fn update_of(
    entry: &packwiz::IndexEntry,
    current_version: String,
    latest: ProjectVersion,
) -> AvailableUpdate {
    AvailableUpdate {
        file_name: entry.data.filename.clone(),
        name: entry.data.name.clone(),
        current_version,
        latest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jar_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::{Cursor, Write};
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            archive
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            archive.write_all(bytes).unwrap();
        }
        archive.finish().unwrap().into_inner()
    }

    fn fabric_jar(text: &str) -> Vec<Descriptor> {
        modcompat::descriptors_of_jar(std::io::Cursor::new(jar_bytes(&[(
            "fabric.mod.json",
            text.as_bytes(),
        )])))
        .unwrap()
    }

    fn dependency_jar(descriptors: Vec<Descriptor>, enabled: bool) -> DependencyJar {
        DependencyJar {
            path: PathBuf::new(),
            descriptors,
            enabled,
        }
    }

    #[test]
    fn dependency_catalog_urls_require_https_and_no_credentials() {
        assert!(dependency_url_allowed(
            "https://cdn.modrinth.com/data/project/version/mod.jar"
        ));
        for url in [
            "http://cdn.modrinth.com/mod.jar",
            "file:///tmp/mod.jar",
            "https://user:password@cdn.modrinth.com/mod.jar",
            "not a URL",
        ] {
            assert!(!dependency_url_allowed(url), "{url}");
        }
    }

    #[test]
    fn local_dependencies_satisfy_every_parent_and_alternative_constraint() {
        let state = dependency_state_of(
            vec![
                dependency_jar(
                    fabric_jar(r#"{"id":"parent-a","depends":{"shared":["^1","^3"]}}"#),
                    true,
                ),
                dependency_jar(
                    fabric_jar(r#"{"id":"parent-b","depends":{"shared":">=1.5 <2"}}"#),
                    true,
                ),
            ],
            Loader::Fabric,
        );
        assert_eq!(state.missing, ["shared"]);
        let ctx = ctx(&[Loader::Fabric]);
        for (version, expected) in [
            ("1.4", false),
            ("1.6", true),
            ("2.0", false),
            ("3.0", false),
        ] {
            let candidate = fabric_jar(&format!(
                r#"{{"id":"shared","version":"{version}","depends":{{"minecraft":"1.21.4"}}}}"#
            ));
            assert_eq!(
                valid_dependency_candidate(&candidate, &state, "shared", &ctx),
                expected,
                "{version}"
            );
        }
        let unknown = fabric_jar(r#"{"id":"shared"}"#);
        assert!(!valid_dependency_candidate(
            &unknown, &state, "shared", &ctx
        ));
        let wrong_mc =
            fabric_jar(r#"{"id":"shared","version":"1.6","depends":{"minecraft":"1.20.1"}}"#);
        assert!(!valid_dependency_candidate(
            &wrong_mc, &state, "shared", &ctx
        ));
        let unrelated = fabric_jar(r#"{"id":"not-shared","version":"1.6"}"#);
        assert!(!valid_dependency_candidate(
            &unrelated, &state, "shared", &ctx
        ));
    }

    #[test]
    fn local_dependencies_validate_aliases_and_nested_providers() {
        let nested = jar_bytes(&[(
            "fabric.mod.json",
            br#"{"id":"fabric-module-v0","version":"1.6"}"#,
        )]);
        let api = jar_bytes(&[
            ("fabric.mod.json", br#"{"id":"fabric-api","version":"0.5","provides":["fabric"],"jars":[{"file":"META-INF/jars/module.jar"}]}"#),
            ("META-INF/jars/module.jar", &nested),
        ]);
        let candidate = modcompat::descriptors_of_jar(std::io::Cursor::new(api)).unwrap();
        let parent =
            fabric_jar(r#"{"id":"parent","depends":{"fabric":">=0.5","fabric-module-v0":">=1.5"}}"#);
        let state = dependency_state_of(vec![dependency_jar(parent.clone(), true)], Loader::Fabric);
        assert!(valid_dependency_candidate(
            &candidate,
            &state,
            "fabric-module-v0",
            &ctx(&[Loader::Fabric])
        ));
        let resolved = dependency_state_of(
            vec![
                dependency_jar(parent, true),
                dependency_jar(candidate, true),
            ],
            Loader::Fabric,
        );
        assert!(resolved.missing.is_empty());
        assert!(dependency_aliases("fabric-module-v0").contains(&"fabric-api".to_owned()));
    }

    #[test]
    fn local_dependencies_rescan_transitive_requirements_and_loader_precedence() {
        let parent = fabric_jar(r#"{"id":"parent","depends":{"shared":"*"}}"#);
        let dependency = fabric_jar(r#"{"id":"shared","version":"1","depends":{"transitive":">=2"}}"#);
        let state = dependency_state_of(
            vec![
                dependency_jar(parent, true),
                dependency_jar(dependency, true),
            ],
            Loader::Fabric,
        );
        assert_eq!(state.missing, ["transitive"]);
        let multi = modcompat::descriptors_of_jar(std::io::Cursor::new(jar_bytes(&[
            (
                "fabric.mod.json",
                br#"{"id":"fabric-parent","depends":{"fabric-only":"*"}}"#,
            ),
            (
                "quilt.mod.json",
                br#"{"quilt_loader":{"id":"quilt-parent","depends":["quilt-only"]}}"#,
            ),
        ])))
        .unwrap();
        let quilt = dependency_state_of(vec![dependency_jar(multi, true)], Loader::Quilt);
        assert_eq!(quilt.missing, ["quilt-only"]);
    }

    #[test]
    fn local_dependencies_do_not_overwrite_existing_or_disabled_user_files() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("mods");
        std::fs::create_dir(&folder).unwrap();
        let destination = folder.join("dependency.jar");
        std::fs::write(&destination, b"user file").unwrap();
        assert!(!dependency_destination_available(dir.path(), &[], "dependency.jar").unwrap());
        let source = dir.path().join("downloaded.jar");
        std::fs::write(&source, b"catalog file").unwrap();
        // Even a race after the preflight check cannot replace a user's file.
        assert!(!place_dependency_file(&source, &destination).unwrap());
        assert_eq!(std::fs::read(&destination).unwrap(), b"user file");
        std::fs::rename(&destination, folder.join("DEPENDENCY.JAR.disabled")).unwrap();
        assert!(!dependency_destination_available(dir.path(), &[], "dependency.jar").unwrap());
        assert!(
            !dependency_destination_available(
                dir.path(),
                &[PathBuf::from("/incoming/other.jar")],
                "other.jar"
            )
            .unwrap()
        );
        let new_destination = folder.join("new.jar");
        assert!(place_dependency_file(&source, &new_destination).unwrap());
        assert_eq!(std::fs::read(new_destination).unwrap(), b"catalog file");
        let staging_path;
        {
            let staging = DependencyStaging::new(dir.path()).unwrap();
            staging_path = staging.0.clone();
            std::fs::write(staging.0.join("candidate.jar"), b"staged").unwrap();
        }
        assert!(!staging_path.exists());
    }

    #[tokio::test]
    async fn local_dependencies_leave_existing_providers_unresolved_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx(&[Loader::Fabric]);
        ctx.game_dir = dir.path().to_owned();
        let mods = dir.path().join("mods");
        std::fs::create_dir(&mods).unwrap();
        let parent = jar_bytes(&[(
            "fabric.mod.json",
            br#"{"id":"parent","depends":{"wrong":">=2","disabled":"*"}}"#,
        )]);
        let wrong = jar_bytes(&[("fabric.mod.json", br#"{"id":"wrong","version":"1"}"#)]);
        let disabled = jar_bytes(&[("fabric.mod.json", br#"{"id":"disabled","version":"1"}"#)]);
        for (name, bytes) in [
            ("parent.jar", &parent),
            ("wrong.jar", &wrong),
            ("disabled.jar.disabled", &disabled),
        ] {
            std::fs::write(mods.join(name), bytes).unwrap();
        }
        let clients = Clients::new(crate::download::http_client(), None).unwrap();
        let report =
            install_missing_mod_dependencies(&clients, &ctx, &[], &crate::progress::no_progress())
                .await
                .unwrap();
        assert!(report.installed.is_empty());
        assert_eq!(report.unresolved_dependencies, ["disabled", "wrong"]);
        assert_eq!(std::fs::read(mods.join("wrong.jar")).unwrap(), wrong);
        assert_eq!(
            std::fs::read(mods.join("disabled.jar.disabled")).unwrap(),
            disabled
        );
    }

    #[tokio::test]
    async fn local_dependencies_without_a_loader_do_not_read_files_or_use_the_network() {
        let clients = Clients::new(crate::download::http_client(), None).unwrap();
        let report = install_missing_mod_dependencies(
            &clients,
            &ctx(&[]),
            &[PathBuf::from("missing.jar")],
            &crate::progress::no_progress(),
        )
        .await
        .unwrap();
        assert!(report.installed.is_empty());
        assert_eq!(
            report.unresolved_dependencies,
            ["mod-loader (no enabled mod loader)"]
        );
    }

    struct CatalogServer {
        clients: Clients,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for CatalogServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    impl CatalogServer {
        async fn new(handler: impl Fn(&str, &str) -> (u16, Vec<u8>) + Send + 'static) -> Self {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let mut clients = Clients::new(crate::download::http_client(), None).unwrap();
            clients.modrinth =
                super::super::modrinth::Client::with_base_url(clients.http.clone(), base.clone());
            let task = tokio::spawn(async move {
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut request = Vec::new();
                    let mut buffer = [0; 4096];
                    loop {
                        let length = socket.read(&mut buffer).await.unwrap();
                        if length == 0 {
                            break;
                        }
                        request.extend_from_slice(&buffer[..length]);
                        let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n")
                        else {
                            continue;
                        };
                        let headers = String::from_utf8_lossy(&request[..end]);
                        let body_length = headers
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if request.len() >= end + 4 + body_length {
                            break;
                        }
                    }
                    let request = String::from_utf8_lossy(&request);
                    let path = request
                        .lines()
                        .next()
                        .unwrap()
                        .split_whitespace()
                        .nth(1)
                        .unwrap();
                    let (status, body) = handler(&base, path);
                    let header = format!(
                        "HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    socket.write_all(header.as_bytes()).await.unwrap();
                    socket.write_all(&body).await.unwrap();
                }
            });
            Self { clients, task }
        }
    }

    fn catalog_version(
        base: &str,
        project: &str,
        version: &str,
        bytes: &[u8],
        published: &str,
        dependencies: serde_json::Value,
    ) -> serde_json::Value {
        use sha1::Digest;
        serde_json::json!({
            "id": version, "project_id": project, "name": version, "version_number": "not-the-descriptor-version",
            "version_type": "release", "game_versions": ["1.21.4"], "loaders": ["fabric"],
            "files": [{"url": format!("{base}/download/{version}.jar"), "filename": format!("{version}.jar"),
                "size": bytes.len(), "primary": true, "hashes": {"sha1": hex::encode(sha1::Sha1::digest(bytes))}}],
            "dependencies": dependencies, "date_published": published,
        })
    }

    #[tokio::test]
    async fn install_preserves_invalid_index_targets_and_unrelated_files() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        let mods = game.join("mods");
        let index = mods.join(".index");
        std::fs::create_dir_all(&index).unwrap();
        let marker = game.join("marker.jar");
        std::fs::write(&marker, b"outside marker").unwrap();
        let unrelated = mods.join("new.jar");
        std::fs::write(&unrelated, b"unrelated user mod").unwrap();
        let mut previous = PwMod::default();
        previous.filename = "../marker.jar".into();
        previous.update.modrinth = Some(packwiz::PwModrinth {
            mod_id: "project".into(),
            version: "old".into(),
        });
        packwiz::write(&index, "old", &previous).unwrap();
        let server = CatalogServer::new(|base, path| {
            let value = match path {
                "/version/new" => catalog_version(base, "project", "new", b"catalog mod", "2025", json!([])),
                "/project/project" => json!({"id":"project","slug":"project","title":"Project","description":"test","project_type":"mod","client_side":"required","server_side":"required","categories":[]}),
                "/download/new.jar" => return (200, b"catalog mod".to_vec()),
                _ => return (404, b"{}".to_vec()),
            };
            (200, serde_json::to_vec(&value).unwrap())
        }).await;
        let version = server.clients.modrinth.version("new").await.unwrap();
        let mut context = ctx(&[Loader::Fabric]);
        context.game_dir = game;
        let progress: ProgressFn = std::sync::Arc::new(|_| {});
        let mut report = InstallReport::default();
        assert!(
            install_one(
                &server.clients,
                &context,
                ResourceKind::Mod,
                &version,
                false,
                &mut report,
                &progress
            )
            .await
            .is_err()
        );
        assert_eq!(std::fs::read(&marker).unwrap(), b"outside marker");
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"unrelated user mod");
        previous.filename = "new.jar".into();
        previous.download.hash_format = "sha1".into();
        previous.download.hash = "0000000000000000000000000000000000000000".into();
        packwiz::write(&index, "old", &previous).unwrap();
        assert!(
            install_one(
                &server.clients,
                &context,
                ResourceKind::Mod,
                &version,
                false,
                &mut report,
                &progress
            )
            .await
            .is_err()
        );
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"unrelated user mod");
        std::fs::remove_file(index.join("old.pw.toml")).unwrap();
        install_one(
            &server.clients,
            &context,
            ResourceKind::Mod,
            &version,
            false,
            &mut report,
            &progress,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"unrelated user mod");
        let installed = &report.installed[0].file_name;
        assert_ne!(installed, "new.jar");
        assert_eq!(std::fs::read(mods.join(installed)).unwrap(), b"catalog mod");
        let old_installed = mods.join(installed);
        install_one(
            &server.clients,
            &context,
            ResourceKind::Mod,
            &version,
            false,
            &mut report,
            &progress,
        )
        .await
        .unwrap();
        assert!(!old_installed.exists());
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"unrelated user mod");
        assert_eq!(
            std::fs::read(mods.join(&report.installed[1].file_name)).unwrap(),
            b"catalog mod"
        );
    }

    #[test]
    fn mod_copy_fallback_does_not_replace_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("staged");
        let destination = dir.path().join("mod.jar");
        std::fs::write(&source, b"verified mod").unwrap();
        std::fs::write(&destination, b"user mod").unwrap();
        assert!(!copy_mod_file(&source, &destination).unwrap());
        assert_eq!(std::fs::read(&destination).unwrap(), b"user mod");
        let fresh = dir.path().join("fresh.jar");
        assert!(copy_mod_file(&source, &fresh).unwrap());
        assert_eq!(std::fs::read(&fresh).unwrap(), b"verified mod");
    }

    #[cfg(unix)]
    #[test]
    fn install_rejects_symlink_resource_directories() {
        let dir = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let folder = dir.path().join("mods");
        std::os::unix::fs::symlink(external.path(), &folder).unwrap();
        assert!(install_directory(&folder).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn install_rejects_symlink_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("marker");
        std::fs::write(&marker, b"outside marker").unwrap();
        let link = dir.path().join("old.jar");
        std::os::unix::fs::symlink(&marker, &link).unwrap();
        assert!(checked_previous_file(&link, &PwMod::default()).await.is_err());
        assert_eq!(std::fs::read(&marker).unwrap(), b"outside marker");
    }

    #[tokio::test]
    async fn local_dependency_downloads_validate_versions_then_recheck_transitives() {
        use serde_json::json;
        use sha1::Digest;
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx(&[Loader::Fabric]);
        ctx.game_dir = dir.path().join("game");
        let parent = jar_bytes(&[(
            "fabric.mod.json",
            br#"{"id":"parent","depends":{"shared":">=1.5 <2"}}"#,
        )]);
        let parent_hash = hex::encode(sha1::Sha1::digest(&parent));
        let incoming = dir.path().join("incoming.jar");
        std::fs::write(&incoming, &parent).unwrap();
        let bad = jar_bytes(&[("fabric.mod.json", br#"{"id":"shared","version":"2.5"}"#)]);
        let good = jar_bytes(&[(
            "fabric.mod.json",
            br#"{"id":"shared","version":"1.6","depends":{"transitive":">=2"}}"#,
        )]);
        let transitive = jar_bytes(&[("fabric.mod.json", br#"{"id":"transitive","version":"2.1"}"#)]);
        let server = CatalogServer::new(move |base, path| {
            let version = |project, id, bytes: &[u8], date, deps| catalog_version(base, project, id, bytes, date, deps);
            let value = match path.split('?').next().unwrap() {
                "/version_files" => json!({parent_hash.clone(): version("parent-project", "parent-version", &parent, "2025", json!([{"project_id":"catalog-dependency","version_id":null,"dependency_type":"required"}]))}),
                "/search" => json!({"hits":[{"project_id":"parent-project","slug":"shared","title":"Parent","description":"test","author":"test","downloads":1,"categories":[]}],"offset":0,"total_hits":1}),
                "/project/shared/version" | "/project/parent-project/version" => json!([version("parent-project", "renamed-parent", &good, "2027", json!([]))]),
                "/project/catalog-dependency/version" => json!([
                    version("catalog-dependency", "new-incompatible", &bad, "2026", json!([])),
                    version("catalog-dependency", "old-compatible", &good, "2025", json!([{"project_id":"transitive-project","version_id":null,"dependency_type":"required"}])),
                ]),
                "/project/transitive-project/version" => json!([version("transitive-project", "transitive-version", &transitive, "2026", json!([]))]),
                "/project/catalog-dependency" | "/project/transitive-project" | "/project/parent-project" => {
                    let project = path.rsplit('/').next().unwrap();
                    json!({"id":project,"slug":project,"title":project,"description":"test","project_type":"mod","client_side":"required","server_side":"required","categories":[]})
                }
                "/download/new-incompatible.jar" => return (200, bad.clone()),
                "/download/old-compatible.jar" | "/download/renamed-parent.jar" => return (200, good.clone()),
                "/download/transitive-version.jar" => return (200, transitive.clone()),
                _ => return (404, b"{}".to_vec()),
            };
            (200, serde_json::to_vec(&value).unwrap())
        }).await;
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = events.clone();
        let progress: ProgressFn = std::sync::Arc::new(move |event| recorded.lock().unwrap().push(event));
        let report = install_missing_mod_dependencies(
            &server.clients,
            &ctx,
            &[incoming],
            &progress,
        )
        .await
        .unwrap();
        let events = events.lock().unwrap();
        assert!(events.iter().all(|event| event.done == 0 && event.total == 0));
        for stage in [
            crate::i18n::tr("Checking dependency files", "Проверка файлов зависимостей"),
            crate::i18n::tr("Searching for dependencies", "Поиск зависимостей"),
            &crate::tr_fmt!("Downloading dependency: {}", "Скачивание зависимости: {}", "old-compatible.jar"),
            crate::i18n::tr("Checking downloaded dependency", "Проверка скачанной зависимости"),
            crate::i18n::tr("Final dependency check", "Итоговая проверка зависимостей"),
        ] {
            assert!(events.iter().any(|event| event.stage == stage), "missing stage: {stage}");
        }
        assert_eq!(report.installed.len(), 2);
        assert!(
            report
                .installed
                .iter()
                .all(|resource| resource.project_id != "parent-project")
        );
        assert!(
            report
                .installed
                .iter()
                .all(|resource| resource.is_dependency)
        );
        assert!(report.unresolved_dependencies.is_empty());
        assert!(ctx.game_dir.join("mods/old-compatible.jar").is_file());
        assert!(ctx.game_dir.join("mods/transitive-version.jar").is_file());
        assert!(!ctx.game_dir.join("mods/new-incompatible.jar").exists());
        assert!(
            !ctx.game_dir.join("mods/incoming.jar").exists(),
            "the parent is not installed by repair"
        );
        assert_eq!(
            packwiz::list(&packwiz::index_dir(&ctx.game_dir, ResourceKind::Mod))
                .unwrap()
                .len(),
            2
        );
        assert!(std::fs::read_dir(&ctx.game_dir).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".mod-dependency-")
        }));
    }

    #[tokio::test]
    async fn fabric_api_repairs_even_when_mod_menu_bundles_matching_modules() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx(&[Loader::Fabric]);
        ctx.game_dir = dir.path().join("game");
        let old_module = jar_bytes(&[("fabric.mod.json", br#"{"id":"fabric-screen-api-v1","version":"2.0.6"}"#)]);
        let new_module = jar_bytes(&[("fabric.mod.json", br#"{"id":"fabric-screen-api-v1","version":"2.0.9"}"#)]);
        let menu = jar_bytes(&[
            ("fabric.mod.json", br#"{"id":"modmenu","depends":{"fabric-screen-api-v1":">=1.0.4"},"jars":[{"file":"module.jar"}]}"#),
            ("module.jar", &old_module),
        ]);
        let api = jar_bytes(&[
            ("fabric.mod.json", br#"{"id":"fabric-api","provides":["fabric"],"version":"0.92.12","jars":[{"file":"module.jar"}]}"#),
            ("module.jar", &new_module),
        ]);
        let parent = jar_bytes(&[("fabric.mod.json", br#"{"id":"citresewn","depends":{"fabric":"*"}}"#)]);
        let mods = ctx.game_dir.join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("modmenu.jar"), &menu).unwrap();
        std::fs::write(mods.join("citresewn.jar"), &parent).unwrap();
        let standalone = dependency_state_of(vec![dependency_jar(fabric_jar(r#"{"id":"fabric-screen-api-v1","version":"2.0.6"}"#), true)], Loader::Fabric);
        let descriptors = modcompat::descriptors_of_jar(std::io::Cursor::new(&api)).unwrap();
        assert!(!valid_dependency_candidate(&descriptors, &standalone, "fabric", &ctx));

        let server = CatalogServer::new(move |base, path| {
            let value = match path.split('?').next().unwrap() {
                "/version_files" => json!({}),
                "/project/P7dR8mSH/version" => json!([catalog_version(base, FABRIC_API_PROJECT, "fabric-api", &api, "2026", json!([]))]),
                "/project/P7dR8mSH" => json!({"id":FABRIC_API_PROJECT,"slug":"fabric-api","title":"Fabric API","description":"test","project_type":"mod","client_side":"required","server_side":"required","categories":[]}),
                "/download/fabric-api.jar" => return (200, api.clone()),
                _ => return (500, b"{}".to_vec()), // No generic search or unrelated project requests.
            };
            (200, serde_json::to_vec(&value).unwrap())
        }).await;
        let report = install_missing_mod_dependencies(&server.clients, &ctx, &[], &crate::progress::no_progress()).await.unwrap();
        assert!(report.unresolved_dependencies.is_empty());
        assert_eq!(report.installed.len(), 1);
        assert_eq!(report.installed[0].file_name, "fabric-api.jar");
        assert_eq!(std::fs::read(mods.join("modmenu.jar")).unwrap(), menu);
    }

    #[tokio::test]
    async fn local_dependency_candidates_cache_catalog_versions_for_the_operation() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let requests = Arc::new(AtomicUsize::new(0));
        let observed = requests.clone();
        let server = CatalogServer::new(move |_, path| match path.split('?').next().unwrap() {
            "/search" => (200, br#"{"hits":[],"offset":0,"total_hits":0}"#.to_vec()),
            "/project/shared/version" => {
                observed.fetch_add(1, Ordering::SeqCst);
                (200, b"[]".to_vec())
            }
            _ => (404, b"{}".to_vec()),
        }).await;
        let mut cache = HashMap::new();
        for _ in 0..2 {
            assert!(local_dependency_candidates(&server.clients, &ctx(&[Loader::Fabric]), &[], "shared", &mut cache)
                .await.unwrap().is_empty());
        }
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn local_dependency_unknown_catalog_candidates_are_reported_by_mod_id() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx(&[Loader::Fabric]);
        ctx.game_dir = dir.path().join("game");
        let incoming = dir.path().join("incoming.jar");
        std::fs::write(
            &incoming,
            jar_bytes(&[(
                "fabric.mod.json",
                br#"{"id":"parent","depends":{"unknown_id":">=2"}}"#,
            )]),
        )
        .unwrap();
        let server = CatalogServer::new(|_, path| match path.split('?').next().unwrap() {
            "/version_files" => (200, b"{}".to_vec()),
            "/search" => (200, br#"{"hits":[],"offset":0,"total_hits":0}"#.to_vec()),
            _ => (404, b"{}".to_vec()),
        })
        .await;
        let report = install_missing_mod_dependencies(
            &server.clients,
            &ctx,
            &[incoming],
            &crate::progress::no_progress(),
        )
        .await
        .unwrap();
        assert!(report.installed.is_empty());
        assert_eq!(report.unresolved_dependencies, ["unknown_id"]);
    }

    #[tokio::test]
    async fn local_dependency_network_errors_are_not_reported_as_unresolved() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx(&[Loader::Fabric]);
        ctx.game_dir = dir.path().join("game");
        let incoming = dir.path().join("incoming.jar");
        std::fs::write(
            &incoming,
            jar_bytes(&[(
                "fabric.mod.json",
                br#"{"id":"parent","depends":{"shared":"*"}}"#,
            )]),
        )
        .unwrap();
        let server = CatalogServer::new(|_, _| (503, b"{}".to_vec())).await;
        let error = install_missing_mod_dependencies(
            &server.clients,
            &ctx,
            &[incoming],
            &crate::progress::no_progress(),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, Error::Http { .. }));
    }

    fn ctx(loaders: &[Loader]) -> InstallContext {
        InstallContext {
            game_dir: PathBuf::new(),
            game_version: "1.21.4".into(),
            loaders: loaders.to_vec(),
        }
    }

    #[test]
    fn dependencies_keep_their_own_kind_and_never_enter_a_world() {
        use ResourceKind::*;
        assert!(can_depend_on(ResourcePack, Mod), "a pack's mod dependency goes to mods");
        assert!(can_depend_on(Mod, Mod) && can_depend_on(ResourcePack, ResourcePack));
        assert!(!can_depend_on(DataPack, Mod), "a world folder has no mods");
        assert!(!can_depend_on(Mod, Modpack) && !can_depend_on(Mod, World));
    }

    #[test]
    fn file_names_lose_forbidden_characters_and_traversal() {
        assert_eq!(
            sanitize_file_name("sodium-0.6+mc1.21.jar").unwrap(),
            "sodium-0.6+mc1.21.jar"
        );
        assert_eq!(sanitize_file_name("a/../b:c.jar").unwrap(), "a..bc.jar");
        assert!(sanitize_file_name("..").is_err());
        assert!(sanitize_file_name("///").is_err());
    }

    #[test]
    fn quilt_instances_prefer_the_quilt_api_with_fabric_fallback() {
        assert_eq!(
            candidate_ids(
                &ctx(&[Loader::Quilt, Loader::Fabric]),
                Platform::Modrinth,
                "P7dR8mSH"
            ),
            ["qvIfYCYJ", "P7dR8mSH"]
        );
        assert_eq!(
            candidate_ids(&ctx(&[Loader::Fabric]), Platform::Modrinth, "P7dR8mSH"),
            ["P7dR8mSH"]
        );
        assert_eq!(
            candidate_ids(&ctx(&[Loader::Quilt]), Platform::CurseForge, "306612"),
            ["634179", "306612"]
        );
    }
}
