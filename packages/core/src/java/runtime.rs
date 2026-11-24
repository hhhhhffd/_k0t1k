//! Managed Java runtimes selected from Mojang's runtime index.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use super::detect::executables_in;
use super::probe::{JavaInstall, probe_runtime};
use crate::download::{DownloadItem, download_all, get_json};
use crate::error::{Error, IoContext, Result};
use crate::i18n::tr;
use crate::paths::Paths;
use crate::progress::{ProgressEvent, ProgressFn};
use crate::settings::write_json_atomic;

const CHECK_TTL: Duration = Duration::from_secs(6 * 3600);
const INDEX_TIMEOUT: Duration = Duration::from_secs(3);
const RUNTIME_INDEX_URL: &str = "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

/// `{ platform: { component: [entry] } }`; a component unavailable on a platform has an empty list.
type RuntimeIndex = HashMap<String, HashMap<String, Vec<RuntimeEntry>>>;

#[derive(Deserialize)]
struct RuntimeEntry {
    manifest: Download,
    version: RuntimeName,
}

#[derive(Deserialize)]
struct RuntimeName {
    name: String,
}

#[derive(Default, Deserialize, Serialize)]
struct RuntimeCache {
    active: Option<InstalledRelease>,
    #[serde(default)]
    checked_manifest: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct InstalledRelease {
    id: uuid::Uuid,
    manifest_sha1: String,
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Debug)]
struct ReleaseVersion {
    numbers: Vec<u32>,
    build: Option<u32>,
}

impl ReleaseVersion {
    fn parse(raw: &str) -> Option<Self> {
        let (version, build) = if let Some((version, build)) = raw.split_once('+') {
            (version, Some(build.split('-').next()?.parse().ok()?))
        } else if let Some((version, build)) = raw.split_once("-b") {
            (version, Some(build.parse().ok()?))
        } else {
            (raw, None)
        };
        let mut numbers: Vec<u32> = if let Some(update) = version
            .strip_prefix("8u")
            .or_else(|| version.strip_prefix("1.8.0_"))
        {
            vec![8, 0, update.parse().ok()?]
        } else {
            let version = version.strip_suffix("-LTS").unwrap_or(version);
            version
                .split('.')
                .map(str::parse)
                .collect::<std::result::Result<_, _>>()
                .ok()?
        };
        while numbers.len() > 1 && numbers.last() == Some(&0) {
            numbers.pop();
        }
        Some(Self { numbers, build })
    }

    fn could_update(&self, old: &Self, manifest_changed: bool) -> bool {
        self.numbers > old.numbers
            || self.numbers == old.numbers
                && match (self.build, old.build) {
                    (Some(new), Some(old)) => new > old || new == old && manifest_changed,
                    (Some(_), None) => true,
                    // The index does not always expose the build. Do not redownload an existing
                    // legacy runtime just to learn its manifest; look for future changes instead.
                    _ => manifest_changed,
                }
    }
}

#[derive(Deserialize)]
struct Download {
    sha1: String,
    url: String,
}

#[derive(Deserialize)]
struct Manifest {
    files: BTreeMap<String, ManifestFile>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum ManifestFile {
    Directory,
    File {
        // Only read on unix; Windows has no executable bit.
        #[cfg_attr(not(unix), allow(dead_code))]
        #[serde(default)]
        executable: bool,
        downloads: FileDownloads,
    },
    Link {
        // Only read on unix, where links are created.
        #[cfg_attr(not(unix), allow(dead_code))]
        target: String,
    },
}

#[derive(Deserialize)]
struct FileDownloads {
    raw: Download,
}

/// Key of the running OS and CPU in Mojang's runtime index.
pub fn mojang_platform() -> Result<&'static str> {
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "windows-x64",
        ("windows", "x86") => "windows-x86",
        ("windows", "aarch64") => "windows-arm64",
        ("linux", "x86_64") => "linux",
        ("linux", "x86") => "linux-i386",
        ("macos", "x86_64") => "mac-os",
        ("macos", "aarch64") => "mac-os-arm64",
        (os, arch) => {
            return Err(Error::Other(format!(
                "Mojang provides no Java runtime for {os}/{arch}"
            )));
        }
    };
    Ok(platform)
}

/// Mojang runtime component that ships the given Java major.
pub fn component_for_major(major: u32) -> Option<&'static str> {
    match major {
        8 => Some("jre-legacy"),
        16 => Some("java-runtime-alpha"),
        17 => Some("java-runtime-gamma"),
        21 => Some("java-runtime-delta"),
        25 => Some("java-runtime-epsilon"),
        _ => None,
    }
}

fn component_root(paths: &Paths, component: &str) -> Result<PathBuf> {
    if component.is_empty()
        || !component
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(Error::Other(format!(
            "invalid Java runtime component: {component}"
        )));
    }
    Ok(paths.java_dir().join(component))
}

fn active_release(root: &Path, release: &InstalledRelease) -> PathBuf {
    root.join(".releases").join(release.id.to_string())
}

fn cache_path(root: &Path, platform: &str) -> PathBuf {
    root.join(format!(".current-{platform}.json"))
}

fn load_cache(path: &Path) -> Option<RuntimeCache> {
    match std::fs::read(path)
        .at(path)
        .and_then(|data| Ok(serde_json::from_slice(&data)?))
    {
        Ok(cache) => Some(cache),
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            tracing::warn!("cannot read Java runtime selection: {error}");
            None
        }
    }
}

/// Game executable of the published managed release, with compatibility for older cache layouts.
pub fn managed_java_path(paths: &Paths, component: &str) -> Option<PathBuf> {
    let root = component_root(paths, component).ok()?;
    let current = mojang_platform()
        .ok()
        .and_then(|platform| load_cache(&cache_path(&root, platform)));
    cached_paths(
        &root,
        current.as_ref().and_then(|cache| cache.active.as_ref()),
    )
    .next()
}

fn cached_paths<'a>(
    root: &'a Path,
    active: Option<&'a InstalledRelease>,
) -> impl Iterator<Item = PathBuf> + 'a {
    active
        .into_iter()
        .flat_map(move |release| executables_in(&active_release(root, release)))
        .chain(executables_in(root))
}

/// Install or update the managed runtime, returning the game executable.
pub async fn install_runtime(
    paths: &Paths,
    client: &reqwest::Client,
    component: &str,
    progress: &ProgressFn,
) -> Result<PathBuf> {
    select_runtime(paths, client, component, &[], true, progress)
        .await?
        .map(|install| install.path)
        .ok_or_else(|| Error::Other(format!("Java runtime {component} is not available")))
}

pub(super) async fn select_runtime(
    paths: &Paths,
    client: &reqwest::Client,
    component: &str,
    majors: &[u32],
    auto_download: bool,
    progress: &ProgressFn,
) -> Result<Option<JavaInstall>> {
    let root = component_root(paths, component)?;
    let platform = mojang_platform();
    let cache_file = platform
        .as_ref()
        .ok()
        .map(|platform| cache_path(&root, platform));
    let cache = cache_file.as_deref().and_then(load_cache);
    let active = cache.as_ref().and_then(|cache| cache.active.as_ref());
    let mut fallback = None;
    for path in cached_paths(&root, active) {
        match probe_runtime(&path).await {
            Ok((install, raw)) if majors.is_empty() || majors.contains(&install.major) => {
                fallback = Some((install, raw));
                break;
            }
            Ok((install, _)) => tracing::warn!(
                "managed Java {component} has incompatible major {}",
                install.major
            ),
            Err(error) => tracing::warn!("managed Java {component} is broken: {error}"),
        }
    }
    let recently_checked = cache.is_some()
        && cache_file
            .as_ref()
            .and_then(|path| {
                std::fs::metadata(path)
                    .ok()?
                    .modified()
                    .ok()?
                    .elapsed()
                    .ok()
            })
            .is_some_and(|age| age < CHECK_TTL);
    let working_release = active.filter(|release| {
        fallback
            .as_ref()
            .is_some_and(|(install, _)| install.path.starts_with(active_release(&root, release)))
    });
    if !auto_download
        || fallback.is_some() && recently_checked && (active.is_none() || working_release.is_some())
    {
        return Ok(fallback.map(|(install, _)| install));
    }
    let updated = async {
        let platform = platform?;
        let cache_file = cache_path(&root, platform);
        progress(ProgressEvent {
            task: format!("java:{component}"),
            stage: tr("Checking for Java updates", "Проверка обновлений Java").to_owned(),
            done: 0,
            total: 0,
        });
        let mut index: RuntimeIndex =
            tokio::time::timeout(INDEX_TIMEOUT, get_json(client, RUNTIME_INDEX_URL))
                .await
                .map_err(|_| Error::Other("Java runtime index request timed out".to_owned()))??;
        let entry = index
            .remove(platform)
            .and_then(|mut components| components.remove(component))
            .and_then(|entries| entries.into_iter().next())
            .ok_or_else(|| {
                Error::Other(format!(
                    "Java runtime {component} is not available for {platform}"
                ))
            })?;
        let advertised = ReleaseVersion::parse(&entry.version.name);
        let installed = fallback
            .as_ref()
            .and_then(|(_, raw)| ReleaseVersion::parse(raw));
        if fallback.is_some() {
            let same_manifest = working_release.is_some_and(|release| {
                release
                    .manifest_sha1
                    .eq_ignore_ascii_case(&entry.manifest.sha1)
            });
            let manifest_changed = cache
                .as_ref()
                .and_then(|cache| cache.checked_manifest.as_ref())
                .is_some_and(|seen| !seen.eq_ignore_ascii_case(&entry.manifest.sha1));
            let compatible_update =
                advertised
                    .as_ref()
                    .zip(installed.as_ref())
                    .is_some_and(|(new, old)| {
                        new.numbers[0] == old.numbers[0] && new.could_update(old, manifest_changed)
                    });
            if same_manifest || !compatible_update {
                write_json_atomic(
                    &cache_file,
                    &RuntimeCache {
                        active: working_release.cloned(),
                        checked_manifest: Some(entry.manifest.sha1.clone()),
                    },
                )?;
                return Ok(None);
            }
        }
        install_release(
            paths,
            &root,
            &cache_file,
            client,
            component,
            majors,
            &entry,
            (advertised.as_ref(), installed.as_ref()),
            progress,
        )
        .await
        .map(Some)
    }
    .await;
    match (updated, fallback) {
        (Ok(Some(install)), _) => Ok(Some(install)),
        (Ok(None), old) => Ok(old.map(|(install, _)| install)),
        (Err(error), Some((install, _))) => {
            tracing::warn!(
                "could not check or install Java {component}, keeping cached version: {error}"
            );
            Ok(Some(install))
        }
        (Err(error), None) => Err(error),
    }
}

async fn install_release(
    paths: &Paths,
    root: &Path,
    cache_file: &Path,
    client: &reqwest::Client,
    component: &str,
    majors: &[u32],
    entry: &RuntimeEntry,
    versions: (Option<&ReleaseVersion>, Option<&ReleaseVersion>),
    progress: &ProgressFn,
) -> Result<JavaInstall> {
    let url = &entry.manifest.url;
    let http = |source| Error::Http {
        url: url.clone(),
        source,
    };
    let response = client
        .get(url)
        .send()
        .await
        .map_err(http)?
        .error_for_status()
        .map_err(http)?;
    let bytes = response.bytes().await.map_err(http)?;
    let manifest = parse_verified_manifest(&entry.manifest, &bytes)?;
    verify_manifest_paths(&manifest)?;

    let release = InstalledRelease {
        id: uuid::Uuid::new_v4(),
        manifest_sha1: entry.manifest.sha1.clone(),
    };
    let tmp = paths.java_dir().join(".tmp");
    let staging = tmp.join(release.id.to_string());
    let mut unpublished = UnpublishedRuntime(Some(staging.clone()));
    let task = format!("java:{component}");
    stage_runtime(client, &manifest, &staging, &task, progress).await?;
    let java = executables_in(&staging).into_iter().next().ok_or_else(|| {
        Error::Other(format!(
            "Java runtime {component} contains no java executable"
        ))
    })?;
    let (mut install, raw) = probe_runtime(&java).await?;
    let (advertised, previous) = versions;
    if (!majors.is_empty() && !majors.contains(&install.major))
        || advertised.is_some_and(|version| version.numbers[0] != install.major)
        || previous.is_some_and(|previous| {
            ReleaseVersion::parse(&raw).is_none_or(|version| &version < previous)
        })
    {
        return Err(Error::Other(format!(
            "Java runtime {component} reported unexpected version {raw}"
        )));
    }

    // No published release is moved or deleted, even if Minecraft is using it right now.
    let destination = active_release(root, &release);
    let parent = root.join(".releases");
    std::fs::create_dir_all(&parent).at(&parent)?;
    let relative = java
        .strip_prefix(&staging)
        .map_err(|e| Error::Other(e.to_string()))?;
    std::fs::rename(&staging, &destination).at(&destination)?;
    unpublished.0 = Some(destination.clone());
    remove_empty_dir(&tmp);
    install.path = destination.join(relative);
    write_json_atomic(
        cache_file,
        &RuntimeCache {
            active: Some(release),
            checked_manifest: Some(entry.manifest.sha1.clone()),
        },
    )?;
    unpublished.0 = None;
    Ok(install)
}

struct UnpublishedRuntime(Option<PathBuf>);

impl Drop for UnpublishedRuntime {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            remove_staging(path);
        }
    }
}

fn parse_verified_manifest(download: &Download, bytes: &[u8]) -> Result<Manifest> {
    let actual = hex::encode(Sha1::digest(bytes));
    if !actual.eq_ignore_ascii_case(&download.sha1) {
        return Err(Error::HashMismatch {
            url: download.url.clone(),
            expected: download.sha1.clone(),
            actual,
        });
    }
    Ok(serde_json::from_slice(bytes)?)
}

async fn stage_runtime(
    client: &reqwest::Client,
    manifest: &Manifest,
    staging: &Path,
    task: &str,
    progress: &ProgressFn,
) -> Result<()> {
    let mut items = Vec::new();
    for (relative, file) in &manifest.files {
        let target = staging.join(relative);
        match file {
            ManifestFile::Directory => std::fs::create_dir_all(&target).at(&target)?,
            ManifestFile::File { downloads, .. } => items.push(DownloadItem {
                url: downloads.raw.url.clone(),
                path: target,
                sha1: Some(downloads.raw.sha1.clone()),
            }),
            ManifestFile::Link { .. } => {}
        }
    }
    std::fs::create_dir_all(staging).at(staging)?;

    download_all(client, items, task, "Downloading Java runtime", progress).await?;

    #[cfg(unix)]
    apply_unix_metadata(manifest, staging)?;
    Ok(())
}

/// Executable bits and symlinks. Windows skips both: it has no executable bit, and the links
/// only point at duplicate license files under `legal/`, as in Prism.
#[cfg(unix)]
fn apply_unix_metadata(manifest: &Manifest, staging: &Path) -> Result<()> {
    use std::os::unix::fs::{PermissionsExt, symlink};

    for (relative, file) in &manifest.files {
        let target = staging.join(relative);
        match file {
            ManifestFile::File {
                executable: true, ..
            } => {
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))
                    .at(&target)?;
            }
            ManifestFile::Link {
                target: link_target,
            } => {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent).at(parent)?;
                }
                symlink(link_target, &target).at(&target)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Reject manifest entries that would be written outside the runtime directory.
fn verify_manifest_paths(manifest: &Manifest) -> Result<()> {
    for relative in manifest.files.keys() {
        let escapes = Path::new(relative)
            .components()
            .any(|part| !matches!(part, Component::Normal(_)));
        if escapes {
            return Err(Error::Other(format!(
                "Java runtime manifest contains an unsafe path: {relative}"
            )));
        }
    }
    Ok(())
}

fn remove_staging(staging: &Path) {
    if let Err(error) = std::fs::remove_dir_all(staging)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(
            "could not remove Java staging dir {}: {error}",
            staging.display()
        );
    }
    if let Some(root) = staging.parent() {
        remove_empty_dir(root);
    }
}

/// `remove_dir` only succeeds on an empty folder, so the staging dir of another install is never touched.
fn remove_empty_dir(dir: &Path) {
    let _ = std::fs::remove_dir(dir);
}

/// Startup cleanup: installs are never resumed, so whatever `java/.tmp` holds is an interrupted one.
pub fn remove_leftover_staging(paths: &Paths) {
    let staging = paths.java_dir().join(".tmp");
    if let Err(error) = std::fs::remove_dir_all(&staging)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(
            "could not remove leftover Java staging dir {}: {error}",
            staging.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_index_and_manifest_shapes() {
        let index: RuntimeIndex = serde_json::from_str(
            r#"{"linux":{"java-runtime-delta":[{"availability":{"group":1,"progress":100},
                "manifest":{"sha1":"ab","size":1,"url":"https://x/m.json"},
                "version":{"name":"21.0.7","released":"2025"}}],"jre-legacy":[]}}"#,
        )
        .unwrap();
        assert_eq!(
            index["linux"]["java-runtime-delta"][0].manifest.url,
            "https://x/m.json"
        );
        assert!(index["linux"]["jre-legacy"].is_empty());

        let manifest: Manifest = serde_json::from_str(
            r#"{"files":{"bin":{"type":"directory"},
                "bin/java":{"type":"file","executable":true,"downloads":{"raw":{"sha1":"cd","size":2,"url":"https://x/j"},
                    "lzma":{"sha1":"ef","size":1,"url":"https://x/jl"}}},
                "legal/a":{"type":"link","target":"../b/a"}}}"#,
        )
        .unwrap();
        assert_eq!(manifest.files.len(), 3);
        assert!(matches!(
            manifest.files["bin/java"],
            ManifestFile::File {
                executable: true,
                ..
            }
        ));
        verify_manifest_paths(&manifest).unwrap();
    }

    #[test]
    fn verifies_manifest_hash_before_parsing() {
        let body = br#"{"files":{}}"#;
        let mut download = Download {
            sha1: hex::encode(Sha1::digest(body)),
            url: "https://example.invalid/manifest".to_owned(),
        };
        assert!(parse_verified_manifest(&download, body).is_ok());
        download.sha1 = "0000000000000000000000000000000000000000".to_owned();
        assert!(matches!(
            parse_verified_manifest(&download, body),
            Err(Error::HashMismatch { .. })
        ));
    }

    #[test]
    fn unsafe_manifest_paths_are_rejected() {
        for bad in ["../evil", "/abs", "a/../../b"] {
            let manifest: Manifest = serde_json::from_str(&format!(
                r#"{{"files":{{"{bad}":{{"type":"directory"}}}}}}"#
            ))
            .unwrap();
            assert!(verify_manifest_paths(&manifest).is_err(), "{bad}");
        }
    }

    #[test]
    fn compares_legacy_patch_and_build_numbers() {
        let version = |value| ReleaseVersion::parse(value).unwrap();
        assert!(version("8u472").could_update(&version("1.8.0_202-b08"), false));
        assert!(version("21.0.13.1+2-LTS") > version("21.0.13+11"));
        assert!(version("25.0.5+11").could_update(&version("25.0.5+9"), false));
        assert!(!version("25.0.5+6").could_update(&version("25.0.5+9"), true));
        assert!(!version("25.0.5").could_update(&version("25.0.5+9"), false));
        assert!(version("25.0.5").could_update(&version("25.0.5+9"), true));
        assert!(version("16.0.1.9.1") > version("16.0.1"));
        assert!(ReleaseVersion::parse("21-ea+14").is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn publishes_only_a_verified_non_downgrade_and_preserves_the_old_java() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

        let data = tempfile::tempdir().unwrap();
        let paths = Paths::new(data.path());
        let component = "java-runtime-delta";
        let platform = mojang_platform().unwrap();
        let root = component_root(&paths, component).unwrap();
        let pointer = cache_path(&root, platform);
        let old = root.join("bin/java");
        super::super::test_support::write_fake_java(&old, "21.0.7");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let java =
            b"#!/bin/sh\necho '    java.version = 21.0.8' >&2\necho '    os.arch = amd64' >&2\n";
        let manifest = serde_json::json!({ "files": { "bin/java": {
            "type": "file", "executable": true, "downloads": { "raw": { "sha1": hex::encode(Sha1::digest(java)), "url": format!("{base}/java") } }
        }}}).to_string();
        let entry = RuntimeEntry {
            manifest: Download {
                sha1: hex::encode(Sha1::digest(&manifest)),
                url: format!("{base}/manifest"),
            },
            version: RuntimeName {
                name: "21.0.8".to_owned(),
            },
        };
        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = tokio::io::BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                let body = if line.starts_with("GET /manifest ") {
                    manifest.as_bytes()
                } else {
                    java
                };
                let socket = socket.get_mut();
                socket
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                socket.write_all(body).await.unwrap();
            }
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let progress = crate::progress::no_progress();
        let new = ReleaseVersion::parse("21.0.8").unwrap();
        let newer = ReleaseVersion::parse("21.0.9").unwrap();
        let downgrade = install_release(
            &paths,
            &root,
            &pointer,
            &client,
            component,
            &[21],
            &entry,
            (Some(&new), Some(&newer)),
            &progress,
        )
        .await;
        assert!(downgrade.is_err());
        assert!(!pointer.exists());
        assert_eq!(
            managed_java_path(&paths, component).as_deref(),
            Some(old.as_path())
        );

        let previous = ReleaseVersion::parse("21.0.7").unwrap();
        let installed = install_release(
            &paths,
            &root,
            &pointer,
            &client,
            component,
            &[21],
            &entry,
            (Some(&new), Some(&previous)),
            &progress,
        )
        .await
        .unwrap();
        assert_eq!(
            managed_java_path(&paths, component).as_deref(),
            Some(installed.path.as_path())
        );
        assert!(old.exists());
        assert!(!paths.java_dir().join(".tmp").exists());
        assert_eq!(
            select_runtime(&paths, &client, component, &[21], true, &progress)
                .await
                .unwrap()
                .unwrap(),
            installed
        );
        server.await.unwrap();
    }

    #[test]
    fn major_to_component() {
        assert_eq!(component_for_major(8), Some("jre-legacy"));
        assert_eq!(component_for_major(21), Some("java-runtime-delta"));
        assert_eq!(component_for_major(11), None);
    }
}
