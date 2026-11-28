//! Fabric mod projects: bounded import, reviewed text edits and verification of the packaged artifact.
//! Project paths are portable paths inside a private workspace, never host paths or commands.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};

use crate::{Error, Result};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_FILES: usize = 4096;
pub const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_JAR_BYTES: usize = 128 * 1024 * 1024;
const MAX_PROJECT_BYTES: usize = 256 * 1024 * 1024;
const MAX_ENTRIES: usize = 32_768;
const FABRIC_DESCRIPTOR: &str = "src/main/resources/fabric.mod.json";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SourcePreview {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum SourceError {
    #[error("not an editable project path: {0}")]
    InvalidPath(String),
    #[error("conflicting project path: {0}")]
    DuplicatePath(String),
    #[error("too many Java source files")]
    TooManyFiles,
    #[error("Java source exceeds size limit: {0}")]
    FileTooLarge(String),
    #[error("Java sources exceed total size limit")]
    TotalTooLarge,
}

/// A snapshot contains only validated source paths and bounded UTF-8 content.
#[derive(Clone, Debug, Default)]
pub struct SourceSet {
    files: BTreeMap<String, String>,
}

impl SourceSet {
    pub fn new(files: Vec<SourcePreview>) -> std::result::Result<Self, SourceError> {
        let mut result = Self::default();
        result.apply(files)?;
        Ok(result)
    }

    /// Apply replacements atomically, preserving files not mentioned in `changes`.
    pub fn apply(&mut self, changes: Vec<SourcePreview>) -> std::result::Result<(), SourceError> {
        if changes.len() > MAX_FILES {
            return Err(SourceError::TooManyFiles);
        }
        let mut seen = BTreeSet::new();
        let mut total = self.files.values().map(String::len).sum::<usize>();
        for file in &changes {
            validate_path(&file.path)?;
            if file.content.len() > MAX_FILE_BYTES {
                return Err(SourceError::FileTooLarge(file.path.clone()));
            }
            if !seen.insert(file.path.to_lowercase()) {
                return Err(SourceError::DuplicatePath(file.path.clone()));
            }
            total = total - self.files.get(&file.path).map_or(0, String::len) + file.content.len();
        }
        let new = changes.iter().filter(|f| !self.files.contains_key(&f.path));
        if self.files.len() + new.clone().count() > MAX_FILES {
            return Err(SourceError::TooManyFiles);
        }
        if total > MAX_TOTAL_BYTES {
            return Err(SourceError::TotalTooLarge);
        }
        check_file_tree(
            self.files
                .keys()
                .map(String::as_str)
                .chain(new.map(|f| f.path.as_str())),
        )?;
        self.files
            .extend(changes.into_iter().map(|f| (f.path, f.content)));
        Ok(())
    }

    pub fn content(&self, path: &str) -> Option<&str> {
        self.files.get(path).map(String::as_str)
    }

    pub fn previews(&self) -> Vec<SourcePreview> {
        self.files
            .iter()
            .map(|(path, content)| SourcePreview {
                path: path.clone(),
                content: content.clone(),
            })
            .collect()
    }
}

fn validate_path(path: &str) -> std::result::Result<(), SourceError> {
    // A selected Java source root can supply package-relative compilation units.
    let valid = safe_archive_path(path)
        && !private_path(path)
        && (editable_path(path) || path.ends_with(".java"));
    if valid {
        Ok(())
    } else {
        Err(SourceError::InvalidPath(path.to_owned()))
    }
}

fn is_windows_device(part: &str) -> bool {
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM¹"
            | "COM²"
            | "COM³"
            | "LPT¹"
            | "LPT²"
            | "LPT³"
    ) || (stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

/// Validate a complete source snapshot before presenting it to a compiler.
pub fn validate_sources(files: &[SourcePreview]) -> Result<()> {
    SourceSet::new(files.to_vec())
        .map(|_| ())
        .map_err(|e| Error::Other(e.to_string()))
}

/// Imported data is never executed; private fields retain resources and class names
/// so rebuilding cannot silently discard them.
#[derive(Clone, Debug)]
pub struct JavaProject {
    pub id: String,
    pub name: String,
    pub entrypoint: String,
    pub sources: Vec<SourcePreview>,
    pub bytecode_only: bool,
    metadata: serde_json::Value,
    resources: BTreeMap<String, Vec<u8>>,
    original_bytecode: BTreeMap<String, Vec<u8>>,
    descriptor: String,
    gradle_project: bool,
}

impl JavaProject {
    /// True only when the imported metadata proves the loader version fits.
    pub fn supports_fabric_loader(&self, version: &str) -> bool {
        let Some(value) = self
            .metadata
            .get("depends")
            .and_then(|v| v.get("fabricloader"))
        else {
            return true; // Fabric treats an omitted dependency as unconstrained.
        };
        let alternatives = match value {
            serde_json::Value::String(s) => vec![s.clone()],
            serde_json::Value::Array(items) if !items.is_empty() => {
                let Some(values) = items
                    .iter()
                    .map(|v| v.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
                else {
                    return false;
                };
                values
            }
            _ => return false,
        };
        crate::content::modcompat::satisfies(crate::content::Loader::Fabric, &alternatives, version)
            == Some(true)
    }
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Other(message.into())
}

/// Convert only Java command arguments, never executable paths, to a form Java can read.
pub(crate) fn jdk_argument_path(path: &std::path::Path) -> Result<&std::path::Path> {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let path = dunce::simplified(path);
        if matches!(path.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Verbatim(_) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(_, _) | Prefix::DeviceNS(_)))
        {
            return Err(invalid(
                "This Windows path cannot safely be passed to Java; select a shorter local path without reserved names",
            ));
        }
        Ok(path)
    }
    #[cfg(not(windows))]
    {
        Ok(path)
    }
}

/// Read an installable Fabric JAR without executing its classes, processing its manifest classpath,
/// or making a build script from anything stored in the JAR. Classes are kept for local recovery.
pub fn inspect_jar(bytes: &[u8]) -> Result<JavaProject> {
    let mut entries = jar_entries(bytes)?;
    let descriptor = entries
        .remove("fabric.mod.json")
        .ok_or_else(|| invalid("No fabric.mod.json at the root of this JAR"))?;
    if descriptor.len() > MAX_FILE_BYTES {
        return Err(invalid("Fabric descriptor is too large"));
    }
    let metadata: serde_json::Value = serde_json::from_slice(&descriptor)?;
    let mut project = project_metadata(metadata, FABRIC_DESCRIPTOR, false, &BTreeMap::new())?;
    project.sources.push(SourcePreview {
        path: FABRIC_DESCRIPTOR.into(),
        content: String::from_utf8(descriptor)
            .map_err(|_| invalid("Invalid UTF-8 Fabric descriptor"))?,
    });
    for (name, data) in entries {
        if name.ends_with(".class") {
            project.original_bytecode.insert(name, data);
            continue;
        }
        if signed_entry(&name) {
            return Err(invalid(
                "This JAR is signed. Open the author's source project to build and sign a new release.",
            ));
        }
        // A path embedded in an installed mod is a runtime resource, not permission to
        // supply a Gradle init/build script. Only a user-selected source folder can do that.
        let path = if source_unit(&name) {
            name
        } else if (name.ends_with(".java") || name.ends_with(".kt"))
            && !name.starts_with("assets/")
            && !name.starts_with("data/")
        {
            let language = if name.ends_with(".kt") {
                "kotlin"
            } else {
                "java"
            };
            format!("src/main/{language}/{name}")
        } else if name.eq_ignore_ascii_case("META-INF/MANIFEST.MF") {
            "gradle/imported-manifest.mf".into()
        } else {
            format!("src/main/resources/{name}")
        };
        project.add_input(path, data)?;
    }
    project.validate_tree()?;
    project.bytecode_only = project.needs_sources(&project.sources);
    Ok(project)
}

fn jar_entries(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    read_zip_entries(bytes, |_| true)
}
fn read_zip_entries(
    bytes: &[u8],
    include: impl Fn(&str) -> bool,
) -> Result<BTreeMap<String, Vec<u8>>> {
    if bytes.len() > MAX_JAR_BYTES {
        return Err(invalid("Mod JAR exceeds 128 MiB"));
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    if archive.len() > MAX_ENTRIES {
        return Err(invalid("Mod JAR contains too many entries"));
    }
    // The name-indexed reader otherwise hides exact duplicate central directory entries.
    archive.validate_header_consistency()?;
    let mut total = 0usize;
    let mut entries = BTreeMap::new();
    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        let name = file.name()?.into_owned();
        let mode = file.unix_mode().unwrap_or(0) & 0o170000;
        if !matches!(mode, 0 | 0o100000 | 0o040000)
            || !safe_archive_path(name.strip_suffix('/').unwrap_or(&name))
        {
            return Err(invalid(format!("Invalid JAR entry: {name}")));
        }
        if file.is_dir() || !include(&name) {
            continue;
        }
        let size: usize = file
            .size()
            .try_into()
            .map_err(|_| invalid("Invalid JAR size"))?;
        if size > MAX_JAR_BYTES || size > MAX_PROJECT_BYTES - total {
            return Err(invalid("Expanded mod JAR exceeds the workshop size limit"));
        }
        total += size;
        let mut data = Vec::new();
        file.take(size as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|e| invalid(e.to_string()))?;
        if data.len() != size || entries.insert(name, data).is_some() {
            return Err(invalid(
                "Duplicate JAR entry or incorrect uncompressed size",
            ));
        }
    }
    check_file_tree(entries.keys().map(String::as_str)).map_err(|e| invalid(e.to_string()))?;
    Ok(entries)
}

fn signed_entry(name: &str) -> bool {
    name.to_ascii_uppercase()
        .strip_prefix("META-INF/")
        .is_some_and(|n| {
            !n.contains('/')
                && (n.starts_with("SIG-")
                    || [".SF", ".RSA", ".DSA", ".EC"]
                        .iter()
                        .any(|ext| n.ends_with(ext)))
        })
}

fn safe_archive_path(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 512
        && name.split('/').count() <= 48
        && name.split('/').all(|p| {
            !p.is_empty()
                && p.len() <= 240
                && p != "."
                && p != ".."
                && !p.ends_with(['.', ' '])
                && !is_windows_device(p)
                && !p
                    .chars()
                    .any(|c| c.is_control() || "<>:\\|?*\"".contains(c))
        })
}

fn check_file_tree<'a>(
    paths: impl Iterator<Item = &'a str>,
) -> std::result::Result<(), SourceError> {
    let mut tree = BTreeMap::new();
    for path in paths {
        for end in path
            .match_indices('/')
            .map(|(i, _)| i)
            .chain(std::iter::once(path.len()))
        {
            let part = &path[..end];
            let is_file = end == path.len();
            if let Some((prior, file)) = tree.insert(part.to_lowercase(), (part, is_file))
                && (prior != part || file || is_file)
            {
                return Err(SourceError::DuplicatePath(path.to_owned()));
            }
        }
    }
    Ok(())
}

fn private_path(path: &str) -> bool {
    path.split('/').any(|part| {
        let p = part.to_ascii_lowercase();
        p.starts_with('.')
            || matches!(
                p.as_str(),
                "local.properties"
                    | "gradle-user-home"
                    | "credentials"
                    | "secrets"
                    | "private"
                    | "id_rsa"
                    | "id_ed25519"
                    | "id_dsa"
                    | "google-services.json"
                    | "service-account.json"
            )
            || p.starts_with("credentials.")
            || p.starts_with("secrets.")
            || p.starts_with("secret.")
            || p.starts_with("service-account-")
            || [".pem", ".key", ".pfx", ".p12", ".jks", ".keystore", ".gpg"]
                .iter()
                .any(|ext| p.ends_with(ext))
    })
}

// Return the kind of a standard Gradle source set and its path within the source root.
fn source_root(path: &str) -> Option<(&str, &str, &str)> {
    let rest = path
        .strip_prefix("src/")
        .or_else(|| path.split_once("/src/").map(|(_, rest)| rest))?;
    let (set, rest) = rest.split_once('/')?;
    let (kind, file) = rest.split_once('/')?;
    Some((set, kind, file))
}
fn source_unit(path: &str) -> bool {
    source_root(path)
        .is_some_and(|(_, kind, _)| matches!(kind, "java" | "kotlin" | "groovy" | "scala"))
        && [".java", ".kt", ".scala", ".groovy"]
            .iter()
            .any(|ext| path.ends_with(ext))
}
fn notice(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    ["LICENSE", "LICENCE", "NOTICE", "COPYING", "CREDITS"]
        .iter()
        .any(|s| {
            name == *s
                || name
                    .strip_prefix(s)
                    .is_some_and(|r| r.starts_with(['.', '-', '_']))
        })
}
fn binary_extension(path: &str) -> bool {
    matches!(
        path.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "jar"
            | "class"
            | "zip"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "ico"
            | "gif"
            | "ogg"
            | "wav"
            | "ttf"
            | "otf"
            | "nbt"
            | "gz"
            | "so"
            | "dll"
            | "dylib"
            | "bin"
    )
}
fn editable_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or("");
    let lower = name.to_ascii_lowercase();
    !binary_extension(path)
        && (source_unit(path)
            || source_root(path).is_some_and(|(_, kind, _)| kind == "resources")
            || name.ends_with(".gradle")
            || name.ends_with(".gradle.kts")
            || name == "gradle.properties"
            || notice(name)
            || lower.starts_with("readme")
            || matches!(name, "gradlew" | "gradlew.bat" | "gradle.lockfile")
            || path.starts_with("gradle/")
                && (name.ends_with(".toml")
                    || name.ends_with(".properties")
                    || name.ends_with(".lockfile")
                    || name.ends_with(".xml")
                    || name == "imported-manifest.mf"))
}
fn permitted_input(path: &str) -> bool {
    editable_path(path)
        || source_root(path).is_some_and(|(_, kind, _)| kind == "resources")
        || path == "gradle/wrapper/gradle-wrapper.jar"
        || (path.starts_with("libs/") || path.starts_with("mod-libs/")) && path.ends_with(".jar")
}
fn property_value(template: &str, properties: &BTreeMap<String, String>) -> String {
    template
        .strip_prefix("${")
        .and_then(|p| p.strip_suffix('}'))
        .and_then(|key| properties.get(key))
        .cloned()
        .unwrap_or_else(|| template.to_owned())
}
fn project_metadata(
    metadata: serde_json::Value,
    descriptor: &str,
    gradle_project: bool,
    properties: &BTreeMap<String, String>,
) -> Result<JavaProject> {
    if metadata["schemaVersion"].as_u64() != Some(1)
        || metadata["version"].as_str().is_none_or(str::is_empty)
    {
        return Err(invalid("Invalid Fabric descriptor schema or mod version"));
    }
    let id = property_value(metadata["id"].as_str().unwrap_or(""), properties);
    if !valid_mod_id(&id) {
        return Err(invalid(
            "Cannot determine a valid Fabric mod ID from fabric.mod.json and gradle.properties",
        ));
    }
    let name = property_value(metadata["name"].as_str().unwrap_or(&id), properties);
    let mut first = String::new();
    for value in entrypoints(&metadata)? {
        if first.is_empty() {
            first = value.1.to_owned();
        }
    }
    Ok(JavaProject {
        id,
        name,
        entrypoint: first,
        sources: Vec::new(),
        bytecode_only: false,
        metadata,
        resources: BTreeMap::new(),
        original_bytecode: BTreeMap::new(),
        descriptor: descriptor.into(),
        gradle_project,
    })
}
fn entrypoints(metadata: &serde_json::Value) -> Result<Vec<(&str, &str)>> {
    let mut result = Vec::new();
    if let Some(raw) = metadata.get("entrypoints") {
        let entries = raw
            .as_object()
            .ok_or_else(|| invalid("Invalid Fabric entrypoints"))?;
        for group in entries.get("main").into_iter().chain(
            entries
                .iter()
                .filter(|(key, _)| key.as_str() != "main")
                .map(|(_, v)| v),
        ) {
            for entry in group
                .as_array()
                .ok_or_else(|| invalid("Invalid Fabric entrypoint list"))?
            {
                let (adapter, value) = if let Some(value) = entry.as_str() {
                    ("default", value)
                } else {
                    (
                        entry["adapter"]
                            .as_str()
                            .ok_or_else(|| invalid("Missing Fabric language adapter"))?,
                        entry["value"]
                            .as_str()
                            .ok_or_else(|| invalid("Invalid Fabric entrypoint value"))?,
                    )
                };
                if value.trim().is_empty() {
                    return Err(invalid("Empty Fabric entrypoint"));
                }
                result.push((adapter, value));
            }
        }
    }
    Ok(result)
}

impl JavaProject {
    fn add_input(&mut self, path: String, data: Vec<u8>) -> Result<()> {
        if private_path(&path) {
            return Err(invalid(
                "Project contains a private configuration file; remove it from the project copy before importing",
            ));
        }
        if editable_path(&path)
            && (source_unit(&path) || std::str::from_utf8(&data).is_ok() && !data.contains(&0))
        {
            if data.len() > MAX_FILE_BYTES {
                return Err(invalid(format!(
                    "Editable project file exceeds {MAX_FILE_BYTES} bytes: {path}"
                )));
            }
            let content = String::from_utf8(data)
                .map_err(|_| invalid(format!("Source file is not UTF-8: {path}")))?;
            if path.rsplit('/').next() == Some("gradle.properties")
                && content
                    .lines()
                    .filter_map(|l| l.trim_start().split_once(['=', ':']))
                    .any(|(key, value)| {
                        let key = key.to_ascii_lowercase();
                        !value.trim().is_empty()
                            && [
                                "password",
                                "secret",
                                "token",
                                "apikey",
                                "api_key",
                                "privatekey",
                                "signing.key",
                            ]
                            .iter()
                            .any(|s| key.contains(s))
                    })
            {
                return Err(invalid(
                    "gradle.properties contains a credential setting; choose a sanitized project copy",
                ));
            }
            self.sources.push(SourcePreview { path, content });
        } else if self.resources.insert(path.clone(), data).is_some() {
            return Err(invalid(format!("Duplicate binary project path: {path}")));
        }
        Ok(())
    }
    fn validate_tree(&self) -> Result<()> {
        validate_sources(&self.sources)?;
        check_file_tree(
            self.resources
                .keys()
                .map(String::as_str)
                .chain(self.sources.iter().map(|f| f.path.as_str())),
        )
        .map_err(|e| invalid(e.to_string()))
    }
    pub fn needs_sources(&self, files: &[SourcePreview]) -> bool {
        !self.original_bytecode.is_empty()
            && !files.iter().any(|f| {
                source_unit(&f.path)
                    || (source_root(&f.path).is_none() && f.path.ends_with(".java"))
            })
    }
    /// Set the target in a reconstructed, editable descriptor *once*. A source project's own
    /// expansion rules are authoritative; materializing later never overrides reviewed changes.
    pub fn initial_sources(&self, minecraft: &str) -> Result<Vec<SourcePreview>> {
        let mut files = self.sources.clone();
        if !self.gradle_project {
            let file = files
                .iter_mut()
                .find(|f| f.path == self.descriptor)
                .ok_or_else(|| invalid("Missing editable Fabric descriptor"))?;
            let mut metadata = self.metadata.clone();
            if !valid_target(minecraft) {
                return Err(invalid("Invalid target Minecraft version"));
            }
            let dependencies = metadata
                .as_object_mut()
                .ok_or_else(|| invalid("Invalid Fabric metadata"))?
                .entry("depends")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .ok_or_else(|| invalid("Invalid Fabric dependencies"))?;
            dependencies.insert("minecraft".into(), minecraft.into());
            file.content = serde_json::to_string_pretty(&metadata)?;
        }
        Ok(files)
    }
    /// Complete source snapshot. Only opaque files are inherited; deleting a reviewed text
    /// file really deletes it. A class-only input cannot be turned into a truncated resource mod.
    pub fn workspace_files(
        &self,
        edited: &[SourcePreview],
        minecraft: &str,
    ) -> Result<BTreeMap<String, Vec<u8>>> {
        if !valid_target(minecraft) {
            return Err(invalid("Invalid target Minecraft version"));
        }
        if self.needs_sources(edited) {
            return Err(invalid(
                "Recover or attach Java sources before building this compiled mod",
            ));
        }
        validate_sources(edited)?;
        let mut files = self.resources.clone();
        for f in edited {
            let path = if !f.path.starts_with("src/")
                && !f.path.contains("/src/")
                && f.path.ends_with(".java")
            {
                format!("src/main/java/{}", f.path)
            } else {
                f.path.clone()
            };
            if files
                .insert(path.clone(), f.content.as_bytes().to_vec())
                .is_some()
            {
                return Err(invalid(format!("Workspace path collision: {path}")));
            }
        }
        check_file_tree(files.keys().map(String::as_str)).map_err(|e| invalid(e.to_string()))?;
        if !files.contains_key(&self.descriptor) {
            return Err(invalid("Cannot build without the reviewed fabric.mod.json"));
        }
        Ok(files)
    }
    /// Verify the selected artifact against the selected loader, not imported metadata.
    /// Other loaders are rejected until their descriptors and bytecode can be verified.
    pub fn check_gradle_artifact_for(
        &self,
        bytes: &[u8],
        edited: &[SourcePreview],
        minecraft: &str,
        target: crate::content::Loader,
        loader_version: &str,
    ) -> Result<()> {
        if target != crate::content::Loader::Fabric {
            return Err(invalid(
                "Artifact verification for this loader is not yet supported",
            ));
        }
        if loader_version.is_empty() || loader_version.len() > 128 {
            return Err(invalid("Invalid loader version"));
        }
        self.check_gradle_artifact(bytes, edited, minecraft)?;
        let entries = jar_entries(bytes)?;
        let metadata: serde_json::Value = serde_json::from_slice(
            entries
                .get("fabric.mod.json")
                .ok_or_else(|| invalid("Missing Fabric descriptor"))?,
        )?;
        let requirement = &metadata["depends"]["fabricloader"];
        let alternatives = match requirement {
            serde_json::Value::String(s) => vec![s.clone()],
            serde_json::Value::Array(items) if !items.is_empty() => items
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| invalid("Invalid Fabric loader dependency"))
                })
                .collect::<Result<Vec<_>>>()?,
            _ => {
                return Err(invalid(
                    "The output mod does not declare a Fabric loader target",
                ));
            }
        };
        if crate::content::modcompat::satisfies(target, &alternatives, loader_version) != Some(true)
        {
            return Err(invalid(format!(
                "The output mod does not declare compatibility with Fabric loader {loader_version}"
            )));
        }
        Ok(())
    }
    /// Verify additional provenance that the build alone cannot prove for a reconstructed JAR.
    pub fn check_gradle_artifact(
        &self,
        bytes: &[u8],
        edited: &[SourcePreview],
        minecraft: &str,
    ) -> Result<()> {
        let entries = jar_entries(bytes)?;
        validate_artifact(&entries, &self.id, minecraft)?;
        if self.gradle_project {
            return Ok(());
        }
        for name in self.original_bytecode.keys() {
            if !entries.contains_key(name) {
                return Err(invalid(format!("Build is missing original class {name}")));
            }
        }
        for (path, data) in &self.resources {
            if let Some(("main" | "client", "resources", name)) = source_root(path) {
                if entries.get(name) != Some(data) {
                    return Err(invalid(format!(
                        "Build did not preserve binary resource {name}"
                    )));
                }
            }
        }
        for f in edited {
            if let Some(("main" | "client", "resources", name)) = source_root(&f.path)
                && (!entries.contains_key(name)
                    || notice(name.rsplit('/').next().unwrap_or(""))
                        && entries[name] != f.content.as_bytes())
            {
                return Err(invalid(format!(
                    "Build did not preserve reviewed resource {name}"
                )));
            }
        }
        Ok(())
    }
}

const GRADLE_ROOT_FILES: [&str; 4] = [
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle",
    "settings.gradle.kts",
];
fn generated_dir(path: &str) -> bool {
    path.split('/').take_while(|p| *p != "src").any(|p| {
        matches!(
            p,
            "build"
                | "target"
                | "node_modules"
                | "out"
                | "run"
                | "runs"
                | "logs"
                | "saves"
                | "crash-reports"
                | "caches"
                | "bin"
                | "dist"
        )
    })
}
/// Import a selected Fabric Gradle folder or source ZIP as data. Never follows links, imports an
/// account home or build cache, or interprets settings, wrapper or build logic on the host.
pub fn import_gradle_project(root: &std::path::Path) -> Result<JavaProject> {
    use crate::error::IoContext;
    use crate::instance::fsutil::is_reparse_path;
    if !root.is_absolute() || is_reparse_path(root)? {
        return Err(invalid(
            "Choose a regular Gradle project folder, not a link",
        ));
    }
    let root = root.canonicalize().at(root)?;
    if root.is_file() {
        if !root
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
        {
            return Err(invalid("Choose a Gradle project directory or source ZIP"));
        }
        let file = std::fs::File::open(&root).at(&root)?;
        if file.metadata().at(&root)?.len() > MAX_JAR_BYTES as u64 {
            return Err(invalid("Source ZIP exceeds size limit"));
        }
        let mut bytes = Vec::new();
        file.take(MAX_JAR_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .at(&root)?;
        if bytes.len() > MAX_JAR_BYTES {
            return Err(invalid("Source ZIP exceeds size limit"));
        }
        return import_gradle_archive(&bytes);
    }
    if !GRADLE_ROOT_FILES
        .iter()
        .any(|name| std::fs::symlink_metadata(root.join(name)).is_ok_and(|m| m.is_file()))
    {
        return Err(invalid(
            "Choose the project root containing build.gradle or settings.gradle",
        ));
    }
    let mut inputs = BTreeMap::new();
    let mut dirs = vec![root.clone()];
    let mut count = 0;
    let mut total = 0usize;
    while let Some(dir) = dirs.pop() {
        for item in std::fs::read_dir(&dir).at(&dir)? {
            let path = item.at(&dir)?.path();
            count += 1;
            if count > MAX_ENTRIES {
                return Err(invalid("Gradle project contains too many entries"));
            }
            let rel = path
                .strip_prefix(&root)
                .map_err(|_| invalid("Project path escaped root"))?
                .to_str()
                .ok_or_else(|| invalid("Invalid project filename"))?;
            #[cfg(windows)]
            let rel = rel.replace('\\', "/");
            let rel: &str = &rel;
            if private_path(rel) {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path).at(&path)?;
            if meta.is_dir() && generated_dir(rel) {
                continue;
            }
            if !safe_archive_path(rel) {
                return Err(invalid("Unsupported project filename"));
            }
            if is_reparse_path(&path)? {
                return Err(invalid(format!("Refusing project link: {rel}")));
            }
            if meta.is_dir() {
                dirs.push(path);
                continue;
            }
            if !permitted_input(rel) {
                continue;
            }
            if !meta.is_file() {
                return Err(invalid(format!("Not a regular project file: {rel}")));
            }
            let canonical = path.canonicalize().at(&path)?;
            if canonical != path {
                return Err(invalid("Project file resolves outside the selected tree"));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.nlink() != 1 {
                    return Err(invalid(format!("Refusing hard-linked project file: {rel}")));
                }
            }
            let limit = MAX_JAR_BYTES.min(MAX_PROJECT_BYTES - total);
            if meta.len() > limit as u64 {
                return Err(invalid("Gradle project exceeds size limit"));
            }
            let file = std::fs::File::open(&path).at(&path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let opened = file.metadata().at(&path)?;
                if (opened.dev(), opened.ino()) != (meta.dev(), meta.ino()) || opened.nlink() != 1 {
                    return Err(invalid("Project file changed during import"));
                }
            }
            let mut data = Vec::new();
            file.take(limit as u64 + 1)
                .read_to_end(&mut data)
                .at(&path)?;
            if data.len() > limit {
                return Err(invalid("Gradle project exceeds size limit"));
            }
            total += data.len();
            inputs.insert(rel.to_owned(), data);
        }
    }
    project_from_inputs(inputs)
}

fn import_gradle_archive(bytes: &[u8]) -> Result<JavaProject> {
    let archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    if archive.len() > MAX_ENTRIES {
        return Err(invalid("Gradle archive contains too many entries"));
    }
    let mut roots = BTreeSet::new();
    for name in archive.file_names() {
        let name = name?;
        let (prefix, base) = name.rsplit_once('/').unwrap_or(("", &name));
        if !prefix.contains('/') && GRADLE_ROOT_FILES.contains(&base) {
            roots.insert(prefix.to_owned());
        }
    }
    let prefix = if roots.contains("") {
        String::new()
    } else if roots.len() == 1 {
        format!("{}/", roots.first().unwrap())
    } else {
        return Err(invalid("Source ZIP needs a single Gradle root"));
    };
    drop(archive);
    let entries = read_zip_entries(bytes, |name| {
        name.strip_prefix(&prefix)
            .is_some_and(|rel| !private_path(rel) && !generated_dir(rel) && permitted_input(rel))
    })?;
    project_from_inputs(
        entries
            .into_iter()
            .map(|(n, data)| (n[prefix.len()..].to_owned(), data))
            .collect(),
    )
}
fn project_from_inputs(inputs: BTreeMap<String, Vec<u8>>) -> Result<JavaProject> {
    let mut descriptors = inputs.iter().filter(|(name, _)| {
        source_root(name).is_some_and(|(set, kind, file)| {
            set != "test" && kind == "resources" && file == "fabric.mod.json"
        })
    });
    let (descriptor, bytes) = descriptors.next().ok_or_else(|| {
        invalid("No Fabric descriptor in the project's Gradle resource directories")
    })?;
    if descriptors.next().is_some() {
        return Err(invalid(
            "Multiple Fabric mods in this project: choose the module for the mod you want to port",
        ));
    }
    let properties: BTreeMap<_, _> = inputs
        .get("gradle.properties")
        .and_then(|v| std::str::from_utf8(v).ok())
        .into_iter()
        .flat_map(str::lines)
        .filter_map(|l| l.trim().split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect();
    if bytes.len() > MAX_FILE_BYTES {
        return Err(invalid("Fabric descriptor is too large"));
    }
    let mut project = project_metadata(
        serde_json::from_slice(bytes)?,
        descriptor,
        true,
        &properties,
    )?;
    for (path, data) in inputs {
        project.add_input(path, data)?;
    }
    project.validate_tree()?;
    Ok(project)
}

fn valid_target(t: &str) -> bool {
    !t.is_empty()
        && t.len() <= 64
        && t.as_bytes()[0].is_ascii_alphanumeric()
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
/// Check an actual JAR by content, not by a successful process exit or a filename in build/libs.
pub fn verify_gradle_artifact(bytes: &[u8], expected_id: &str, minecraft: &str) -> Result<()> {
    validate_artifact(&jar_entries(bytes)?, expected_id, minecraft)
}
fn validate_artifact(
    entries: &BTreeMap<String, Vec<u8>>,
    expected_id: &str,
    minecraft: &str,
) -> Result<()> {
    let raw = entries
        .get("fabric.mod.json")
        .ok_or_else(|| invalid("Build output is not a Fabric mod"))?;
    if raw.len() > MAX_FILE_BYTES {
        return Err(invalid("Fabric descriptor is too large"));
    }
    let m: serde_json::Value = serde_json::from_slice(raw)?;
    if !valid_mod_id(expected_id)
        || !valid_target(minecraft)
        || m["schemaVersion"].as_u64() != Some(1)
        || m["id"].as_str() != Some(expected_id)
        || m["version"]
            .as_str()
            .is_none_or(|s| s.is_empty() || s.contains("${"))
    {
        return Err(invalid(
            "Build output has the wrong mod identity or an unexpanded descriptor",
        ));
    }
    let requirement = &m["depends"]["minecraft"];
    let alternatives: Vec<String> = match requirement {
        serde_json::Value::String(v) => vec![v.clone()],
        serde_json::Value::Array(v) => v
            .iter()
            .map(|s| {
                s.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| invalid("Invalid Minecraft dependency"))
            })
            .collect::<Result<_>>()?,
        _ => {
            return Err(invalid(
                "The output mod does not declare a Minecraft target",
            ));
        }
    };
    if !alternatives
        .iter()
        .any(|v| v == minecraft || v.strip_prefix('=') == Some(minecraft))
        && crate::content::modcompat::satisfies(
            crate::content::Loader::Fabric,
            &alternatives,
            minecraft,
        ) != Some(true)
    {
        return Err(invalid(format!(
            "The output mod does not declare compatibility with Minecraft {minecraft}"
        )));
    }
    let mut checked_classes = BTreeSet::new();
    let mut class = |name: &str| -> Result<()> {
        if !checked_classes.insert(name.to_owned()) {
            return Ok(());
        }
        if !name.split('.').all(|s| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c == '_' || c == '$' || c.is_alphanumeric())
        }) {
            return Err(invalid(format!("Invalid Java class reference {name}")));
        }
        let path = format!("{}.class", name.replace('.', "/"));
        let bytes = entries
            .get(&path)
            .ok_or_else(|| invalid(format!("Build output is missing class {name}")))?;
        if !class_matches(bytes, &path) {
            return Err(invalid(format!("Invalid bytecode for {name}")));
        }
        Ok(())
    };
    for (adapter, value) in entrypoints(&m)? {
        if matches!(adapter, "default" | "kotlin" | "scala") {
            class(value.split_once("::").map_or(value, |(c, _)| c))?;
        }
    }
    if let Some(adapters) = m.get("languageAdapters") {
        for c in adapters
            .as_object()
            .ok_or_else(|| invalid("Invalid language adapters"))?
            .values()
        {
            class(
                c.as_str()
                    .ok_or_else(|| invalid("Invalid language adapter class"))?,
            )?;
        }
    }
    let file = |name: &str| {
        entries
            .get(name)
            .ok_or_else(|| invalid(format!("Build output is missing referenced file {name}")))
    };
    if let Some(configs) = m.get("mixins") {
        for config in configs
            .as_array()
            .ok_or_else(|| invalid("Invalid Fabric mixins field"))?
        {
            let name = config
                .as_str()
                .or_else(|| config["config"].as_str())
                .ok_or_else(|| invalid("Invalid mixin config name"))?;
            let bytes = file(name)?;
            if bytes.len() > MAX_FILE_BYTES {
                return Err(invalid("Mixin config is too large"));
            }
            let c: serde_json::Value = serde_json::from_slice(bytes)?;
            if !c.is_object() {
                return Err(invalid("Invalid mixin config"));
            }
            if let Some(plugin) = c.get("plugin") {
                class(
                    plugin
                        .as_str()
                        .ok_or_else(|| invalid("Invalid mixin plugin class"))?,
                )?;
            }
            if let Some(refmap) = c.get("refmap") {
                file(
                    refmap
                        .as_str()
                        .ok_or_else(|| invalid("Invalid mixin refmap"))?,
                )?;
            }
            for key in ["mixins", "client", "server"] {
                if let Some(classes) = c.get(key) {
                    for entry in classes
                        .as_array()
                        .ok_or_else(|| invalid("Invalid mixin class list"))?
                    {
                        let name = entry
                            .as_str()
                            .ok_or_else(|| invalid("Invalid mixin class name"))?;
                        let pkg = c["package"].as_str().unwrap_or("");
                        class(&if pkg.is_empty() {
                            name.to_owned()
                        } else {
                            format!("{pkg}.{name}")
                        })?;
                    }
                }
            }
        }
    }
    if let Some(path) = m.get("accessWidener") {
        let bytes = file(
            path.as_str()
                .ok_or_else(|| invalid("Invalid access widener path"))?,
        )?;
        let header = std::str::from_utf8(bytes)
            .map_err(|_| invalid("Invalid access widener text"))?
            .lines()
            .map(|line| line.split('#').next().unwrap_or("").trim())
            .find(|line| !line.is_empty())
            .unwrap_or("");
        let mut fields = header.split_whitespace();
        if !matches!(fields.next(), Some("accessWidener" | "classTweaker"))
            || !fields.next().is_some_and(|v| v.starts_with('v'))
            || fields.next().is_none()
        {
            return Err(invalid("Invalid access widener header"));
        }
    }
    if let Some(jars) = m.get("jars") {
        for nested in jars
            .as_array()
            .ok_or_else(|| invalid("Invalid nested JAR list"))?
        {
            let bytes = file(
                nested["file"]
                    .as_str()
                    .ok_or_else(|| invalid("Invalid nested JAR filename"))?,
            )?;
            zip::ZipArchive::new(Cursor::new(bytes))?;
        }
    }
    if entries
        .keys()
        .any(|n| n.ends_with(".java") || n.ends_with(".kt"))
        && !entries.keys().any(|n| n.ends_with(".class"))
    {
        return Err(invalid(
            "Build output contains sources, not compiled classes",
        ));
    }
    Ok(())
}

// Validate the class name and the framing of the class/member tables without loading the class.
// This is a structural artifact check, not a JVM verifier or a game test.
fn class_matches(bytes: &[u8], file: &str) -> bool {
    fn take<'a>(buf: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        let (val, rest) = buf.split_at_checked(n)?;
        *buf = rest;
        Some(val)
    }
    fn short(buf: &mut &[u8]) -> Option<usize> {
        Some(u16::from_be_bytes(take(buf, 2)?.try_into().ok()?) as usize)
    }
    fn attributes(b: &mut &[u8]) -> Option<()> {
        for _ in 0..short(b)? {
            short(b)?; // attribute_name_index
            let len = u32::from_be_bytes(take(b, 4)?.try_into().ok()?) as usize;
            take(b, len)?;
        }
        Some(())
    }
    let parse = || -> Option<bool> {
        let mut b = bytes;
        if take(&mut b, 4)? != b"\xca\xfe\xba\xbe" {
            return Some(false);
        }
        take(&mut b, 4)?;
        let n = short(&mut b)?;
        if n == 0 || n > b.len() {
            return Some(false);
        }
        let mut names = vec![None; n];
        let mut idx = vec![0; n];
        let mut i = 1;
        while i < n {
            match take(&mut b, 1)?[0] {
                1 => {
                    let len = short(&mut b)?;
                    names[i] = Some(take(&mut b, len)?);
                }
                7 => idx[i] = short(&mut b)?,
                8 | 16 | 19 | 20 => {
                    take(&mut b, 2)?;
                }
                3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => {
                    take(&mut b, 4)?;
                }
                15 => {
                    take(&mut b, 3)?;
                }
                5 | 6 => {
                    take(&mut b, 8)?;
                    i += 1;
                }
                _ => return None,
            }
            i += 1;
        }
        take(&mut b, 2)?;
        let this = short(&mut b)?;
        take(&mut b, 2)?; // super_class
        let interfaces = short(&mut b)?;
        take(&mut b, 2 * interfaces)?;
        for _ in 0..2 {
            // fields followed by methods
            for _ in 0..short(&mut b)? {
                take(&mut b, 6)?;
                attributes(&mut b)?;
            }
        }
        attributes(&mut b)?;
        Some(
            b.is_empty()
                && names
                    .get(*idx.get(this)?)?
                    .as_ref()
                    .is_some_and(|&s| Some(s) == file.strip_suffix(".class").map(str::as_bytes)),
        )
    };
    parse() == Some(true)
}

fn valid_mod_id(id: &str) -> bool {
    (2..=64).contains(&id.len())
        && id.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

/// Create an explicitly owned starter with a mod-specific package and identity.
pub fn create_project(id: &str, name: &str) -> Result<JavaProject> {
    if !valid_mod_id(id) {
        return Err(invalid("Invalid Fabric mod id"));
    }
    if name.trim().is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(invalid("Mod name must be 1–80 printable characters"));
    }
    let mut package_suffix = String::from("m");
    for byte in id.bytes() {
        match byte {
            b'_' => package_suffix.push_str("_5f"),
            b'-' => package_suffix.push_str("_2d"),
            _ => package_suffix.push(char::from(byte)),
        }
    }
    let package = format!("workshop.{package_suffix}");
    let entrypoint = format!("{package}.Example");
    starter(id, name, &package, &entrypoint)
}

/// Create a new, explicitly owned starter, unrelated to any imported mod.
pub fn new_project() -> JavaProject {
    starter(
        "workshop_example",
        "Workshop Example",
        "workshop",
        "workshop.Example",
    )
    .expect("valid built-in Fabric descriptor")
}
fn starter(id: &str, name: &str, package: &str, entrypoint: &str) -> Result<JavaProject> {
    let metadata = serde_json::json!({
        "schemaVersion": 1, "id": id, "version": "1.0.0", "name": name, "environment": "*",
        "entrypoints": {"main": [entrypoint]}, "depends": {"fabricloader": "*", "minecraft":"*"}
    });
    let descriptor = serde_json::to_string_pretty(&metadata)?;
    let mut project = project_metadata(metadata, FABRIC_DESCRIPTOR, false, &BTreeMap::new())?;
    project.sources = vec![
        SourcePreview {
            path: format!("src/main/java/{}/Example.java", package.replace('.', "/")),
            content: format!(
                "package {package};\n\nimport net.fabricmc.api.ModInitializer;\n\npublic class Example implements ModInitializer {{\n    @Override public void onInitialize() {{}}\n}}\n"
            ),
        },
        SourcePreview {
            path: FABRIC_DESCRIPTOR.into(),
            content: descriptor,
        },
    ];
    Ok(project)
}

/// Recover candidate Java sources for explicit user review. The caller must
/// independently verify the Java runtime and pinned official decompiler JAR.
/// Imported classes are passed as data, never as classpath or executable code.
pub fn decompile(
    project: &JavaProject,
    java_bin: &std::path::Path,
    verified_decompiler: &std::path::Path,
) -> Result<Vec<SourcePreview>> {
    use crate::error::IoContext;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    if project.original_bytecode.is_empty() {
        return Err(invalid("The imported JAR contains no class files"));
    }
    if !java_bin.is_absolute() || !verified_decompiler.is_absolute() {
        return Err(invalid(
            "Trusted absolute Java and decompiler paths are required",
        ));
    }
    let java = java_bin.canonicalize().at(java_bin)?;
    let decompiler = verified_decompiler.canonicalize().at(verified_decompiler)?;
    if !java.is_file() || !decompiler.is_file() {
        return Err(invalid("Java or verified decompiler not found"));
    }
    let temp = BuildDir::new()?;
    let input = temp.0.join("classes.jar");
    let output = temp.0.join("sources.zip");
    // Internal class names originate in the mod, not the launcher. Use Vineflower's
    // single-file saver so no name it derives from a class becomes a host output path.
    let mut archive = zip::ZipWriter::new(std::fs::File::create(&input).at(&input)?);
    for (name, data) in &project.original_bytecode {
        archive.start_file(name.as_str(), zip::write::SimpleFileOptions::default())?;
        std::io::Write::write_all(&mut archive, data).at(&input)?;
    }
    drop(archive.finish()?);
    let diagnostics = temp.0.join("decompiler.txt");
    let log = std::fs::File::create(&diagnostics).at(&diagnostics)?;
    let log2 = log.try_clone().at(&diagnostics)?;
    let mut cmd = Command::new(&java);
    cmd.env_clear()
        .current_dir(&temp.0)
        .args(["-Xmx256m", "-XX:ActiveProcessorCount=1", "-jar"])
        .arg(jdk_argument_path(&decompiler)?)
        .args([
            "--file",
            "--thread-count=1",
            "--include-classpath=0",
            "--dump-bytecode-on-error=0",
            "--dump-exception-on-error=0",
        ])
        .arg(jdk_argument_path(&input)?)
        .arg(jdk_argument_path(&output)?)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log2));
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    let mut child = cmd.spawn().at(&java)?;
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().at(&java)? {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().at(&java)?;
            child.wait().at(&java)?;
            return Err(invalid("Decompiler timed out after 60 seconds"));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !status.success() {
        let mut bytes = Vec::new();
        std::fs::File::open(&diagnostics)
            .at(&diagnostics)?
            .take(64 * 1024)
            .read_to_end(&mut bytes)
            .at(&diagnostics)?;
        return Err(invalid(format!(
            "Decompiler failed: {}",
            String::from_utf8_lossy(&bytes)
        )));
    }
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&output).at(&output)?)?;
    if archive.len() > MAX_FILES + 1 {
        return Err(invalid("Decompiler produced too many files"));
    }
    let mut sources = Vec::new();
    let mut total = 0;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let path = entry.name()?.into_owned();
        if entry.is_dir() || path == "META-INF/MANIFEST.MF" {
            continue;
        }
        if !path.ends_with(".java") || !safe_archive_path(&path) {
            return Err(invalid("Unexpected decompiler output path"));
        }
        let path = format!("src/main/java/{path}");
        validate_path(&path).map_err(|e| invalid(e.to_string()))?;
        let limit = MAX_FILE_BYTES.min(MAX_TOTAL_BYTES - total);
        let mut content = String::new();
        if entry.size() > limit as u64
            || entry
                .take(limit as u64 + 1)
                .read_to_string(&mut content)
                .at(&output)?
                > limit
        {
            return Err(invalid("Decompiler output exceeds source size limit"));
        }
        total += content.len();
        sources.push(SourcePreview { path, content });
    }
    if sources.is_empty() {
        return Err(invalid("Decompiler produced no Java sources"));
    }
    validate_sources(&sources)?;
    Ok(sources)
}

struct BuildDir(std::path::PathBuf);
impl BuildDir {
    fn new() -> Result<Self> {
        use crate::error::IoContext;
        let path =
            std::env::temp_dir().join(format!("k0t1k-java-workshop-{}", uuid::Uuid::new_v4()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path).at(&path)?;
        Ok(Self(path))
    }
}
impl Drop for BuildDir {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!("Could not remove Java workshop build directory: {error}");
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn java_arguments_simplify_only_safe_windows_paths() {
        use std::path::Path;
        let path = Path::new(r"\\?\C:\Users\Name\loader.jar");
        assert_eq!(
            jdk_argument_path(path).unwrap(),
            Path::new(r"C:\Users\Name\loader.jar")
        );
        assert!(jdk_argument_path(Path::new(r"\\?\C:\CON\loader.jar")).is_err());
        assert!(jdk_argument_path(Path::new(r"\\?\UNC\server\share\loader.jar")).is_err());
    }

    fn source(path: &str, content: &str) -> SourcePreview {
        SourcePreview {
            path: path.into(),
            content: content.into(),
        }
    }

    #[test]
    fn accepts_and_replaces_sources() {
        let mut set =
            SourceSet::new(vec![source("demo/Example.java", "class Example {}")]).unwrap();
        set.apply(vec![source(
            "demo/Example.java",
            "class Example { int n; }",
        )])
        .unwrap();
        assert_eq!(
            set.previews(),
            vec![source("demo/Example.java", "class Example { int n; }")]
        );
    }

    #[test]
    fn rejects_unsafe_paths_and_case_collisions() {
        for path in [
            "../X.java",
            "/X.java",
            "a\\X.java",
            "C:/X.java",
            "a//X.java",
            "CON.java",
            "foo/LPT1.java",
            "X.java/Bad",
        ] {
            assert!(SourceSet::new(vec![source(path, "")]).is_err(), "{path}");
        }
        assert!(matches!(
            SourceSet::new(vec![source("A.java", ""), source("a.java", "")]),
            Err(SourceError::DuplicatePath(_))
        ));
    }

    #[test]
    fn failed_apply_keeps_previous_snapshot() {
        let mut set = SourceSet::new(vec![source("A.java", "before")]).unwrap();
        let before = set.previews();
        assert!(
            set.apply(vec![source("A.java", "after"), source("../B.java", "")])
                .is_err()
        );
        assert_eq!(set.previews(), before);
    }

    #[test]
    fn enforces_size_and_file_count_limits() {
        assert!(matches!(
            SourceSet::new(vec![source("A.java", &"x".repeat(MAX_FILE_BYTES + 1))]),
            Err(SourceError::FileTooLarge(_))
        ));
        let files = (0..MAX_FILES + 1)
            .map(|i| source(&format!("A{i}.java"), ""))
            .collect();
        assert!(matches!(
            SourceSet::new(files),
            Err(SourceError::TooManyFiles)
        ));
        let files = (0..=MAX_TOTAL_BYTES / MAX_FILE_BYTES)
            .map(|i| source(&format!("A{i}.java"), &"x".repeat(MAX_FILE_BYTES)))
            .collect();
        assert!(matches!(
            SourceSet::new(files),
            Err(SourceError::TotalTooLarge)
        ));
    }
}
