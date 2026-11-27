//! Bounded, in-memory Java sources for the Java workshop.
//!
//! Paths are portable relative paths, not paths to open on the host. A caller must
//! still create its own private build directory before writing any sources.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};

use crate::{Error, Result};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_FILES: usize = 32;
pub const MAX_FILE_BYTES: usize = 64 * 1024;
pub const MAX_TOTAL_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SourcePreview {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum SourceError {
    #[error("invalid Java source path: {0}")]
    InvalidPath(String),
    #[error("duplicate Java source path: {0}")]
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
        let mut next = self.files.clone();
        let mut seen = std::collections::BTreeSet::new();
        for file in changes {
            validate_path(&file.path)?;
            if file.content.len() > MAX_FILE_BYTES {
                return Err(SourceError::FileTooLarge(file.path));
            }
            let folded = file.path.to_ascii_lowercase();
            if !seen.insert(folded.clone()) {
                return Err(SourceError::DuplicatePath(file.path));
            }
            if next
                .keys()
                .any(|path| path != &file.path && path.to_ascii_lowercase() == folded)
            {
                return Err(SourceError::DuplicatePath(file.path));
            }
            next.insert(file.path, file.content);
        }
        if next.len() > MAX_FILES {
            return Err(SourceError::TooManyFiles);
        }
        if next.values().map(String::len).sum::<usize>() > MAX_TOTAL_BYTES {
            return Err(SourceError::TotalTooLarge);
        }
        self.files = next;
        Ok(())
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
    let valid = path.len() <= 240
        && path.ends_with(".java")
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.ends_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'$'))
                && !is_windows_device(part)
        });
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
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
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
    original_classes: BTreeSet<String>,
    original_bytecode: BTreeMap<String, Vec<u8>>,
}

impl JavaProject {
    /// True only when the imported metadata proves the loader version fits.
    pub fn supports_fabric_loader(&self, version: &str) -> bool {
        let Some(value) = self
            .metadata
            .get("depends")
            .and_then(|v| v.get("fabricloader"))
        else {
            return false;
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

/// Read a Fabric JAR without extracting or running any part of it.
/// Unsupported files fail closed rather than being discarded in the rebuilt JAR.
pub fn inspect_jar(bytes: &[u8]) -> Result<JavaProject> {
    const MAX_JAR: usize = 32 * 1024 * 1024;
    const MAX_EXPANDED: usize = 32 * 1024 * 1024;
    if bytes.len() > MAX_JAR {
        return Err(invalid("JAR exceeds 32 MiB"));
    }
    let mut jar = zip::ZipArchive::new(Cursor::new(bytes))?;
    if jar.len() > 4096 {
        return Err(invalid("JAR has too many entries"));
    }
    let mut metadata = None;
    let mut resources = BTreeMap::new();
    let mut source_files = Vec::new();
    let mut original_classes = BTreeSet::new();
    let mut original_bytecode = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut total = 0usize;
    for i in 0..jar.len() {
        let mut entry = jar.by_index(i)?;
        let name = entry.name()?.into_owned();
        if entry.is_dir() {
            continue;
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
            || !safe_archive_path(&name)
            || !names.insert(name.to_ascii_lowercase())
        {
            return Err(invalid(format!("Unsafe or duplicate JAR entry: {name}")));
        }
        let size = usize::try_from(entry.size()).map_err(|_| invalid("JAR entry too large"))?;
        total = total
            .checked_add(size)
            .ok_or_else(|| invalid("JAR too large"))?;
        if total > MAX_EXPANDED {
            return Err(invalid("Expanded JAR exceeds 32 MiB"));
        }
        if name.ends_with(".class") {
            if size > 4 * 1024 * 1024 {
                return Err(invalid("Class file exceeds 4 MiB"));
            }
            let mut data = Vec::new();
            entry
                .by_ref()
                .take(size as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|e| invalid(e.to_string()))?;
            if data.len() != size {
                return Err(invalid("Incorrect JAR entry size"));
            }
            original_classes.insert(name.clone());
            original_bytecode.insert(name, data);
            continue;
        }
        let source_path = name.strip_prefix("src/main/java/").unwrap_or(&name);
        if source_path.ends_with(".java") {
            if size > MAX_FILE_BYTES {
                return Err(invalid("JAR source exceeds size limit"));
            }
            let mut data = Vec::new();
            entry
                .by_ref()
                .take(size as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|e| invalid(e.to_string()))?;
            if data.len() != size {
                return Err(invalid("Incorrect JAR entry size"));
            }
            let content =
                String::from_utf8(data).map_err(|_| invalid("Java source is not UTF-8"))?;
            source_files.push(SourcePreview {
                path: source_path.to_owned(),
                content,
            });
        } else if name == "fabric.mod.json" || allowed_resource(&name) {
            if name == "fabric.mod.json" && size > MAX_FILE_BYTES {
                return Err(invalid("Fabric metadata exceeds size limit"));
            }
            let mut data = Vec::new();
            entry
                .by_ref()
                .take(size as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|e| invalid(e.to_string()))?;
            if data.len() != size {
                return Err(invalid("Incorrect JAR entry size"));
            }
            if name == "fabric.mod.json" {
                if data.len() > MAX_FILE_BYTES {
                    return Err(invalid("Fabric metadata exceeds size limit"));
                }
                metadata = Some(serde_json::from_slice::<serde_json::Value>(&data)?);
            } else {
                resources.insert(name, data);
            }
        } else {
            return Err(invalid(format!(
                "Unsupported JAR entry; cannot preserve safely: {name}"
            )));
        }
    }
    validate_sources(&source_files)?;
    let metadata = metadata.ok_or_else(|| invalid("Missing fabric.mod.json"))?;
    if metadata.get("schemaVersion").and_then(|v| v.as_u64()) != Some(1)
        || metadata
            .get("version")
            .and_then(|v| v.as_str())
            .is_none_or(|v| v.is_empty())
    {
        return Err(invalid(
            "Unsupported Fabric metadata schema or missing mod version",
        ));
    }
    let id = metadata
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| invalid("Missing Fabric mod id"))?
        .to_owned();
    if !valid_mod_id(&id) {
        return Err(invalid("Invalid Fabric mod id"));
    }
    if metadata.get("mixins").is_some()
        || metadata.get("accessWidener").is_some()
        || metadata.get("jars").is_some()
    {
        return Err(invalid(
            "Mixins, access wideners and nested JARs are not supported",
        ));
    }
    let entrypoints = metadata
        .get("entrypoints")
        .and_then(|v| v.as_object())
        .ok_or_else(|| invalid("Missing Fabric entrypoints"))?;
    if entrypoints.len() != 1 {
        return Err(invalid(
            "Only a single main Fabric initializer is supported",
        ));
    }
    let main = entrypoints
        .get("main")
        .and_then(|v| v.as_array())
        .ok_or_else(|| invalid("Missing main Fabric initializer"))?;
    if main.len() != 1 {
        return Err(invalid(
            "Only a single main Fabric initializer is supported",
        ));
    }
    let entrypoint = main[0]
        .as_str()
        .ok_or_else(|| invalid("Unsupported Fabric entrypoint"))?
        .to_owned();
    if !entrypoint.split('.').all(|p| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
    }) {
        return Err(invalid("Invalid initializer class name"));
    }
    let name = metadata
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(&id)
        .to_owned();
    Ok(JavaProject {
        id,
        name,
        entrypoint,
        bytecode_only: source_files.is_empty(),
        sources: source_files,
        metadata,
        resources,
        original_classes,
        original_bytecode,
    })
}

fn safe_archive_path(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 240
        && name.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.ends_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'$'))
                && !is_windows_device(part)
        })
}

fn allowed_resource(name: &str) -> bool {
    name == "META-INF/MANIFEST.MF" || name.starts_with("assets/") || name.starts_with("data/") || {
        let upper = name.to_ascii_uppercase();
        !name.contains('/')
            && (upper == "LICENSE"
                || upper.starts_with("LICENSE.")
                || upper == "NOTICE"
                || upper.starts_with("NOTICE."))
    }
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
    let mut project = new_project();
    project.id = id.to_owned();
    project.name = name.to_owned();
    project.entrypoint = entrypoint.clone();
    project.metadata["id"] = id.into();
    project.metadata["name"] = name.into();
    project.metadata["entrypoints"]["main"] = serde_json::json!([entrypoint]);
    project.sources = vec![SourcePreview {
        path: format!("workshop/{package_suffix}/Example.java"),
        content: format!(
            "package {package};\n\nimport net.fabricmc.api.ModInitializer;\n\npublic class Example implements ModInitializer {{\n    @Override public void onInitialize() {{}}\n}}\n"
        ),
    }];
    Ok(project)
}

/// Create a new, explicitly owned starter, unrelated to any imported mod.
pub fn new_project() -> JavaProject {
    let metadata = serde_json::json!({
        "schemaVersion": 1, "id": "workshop_example", "version": "1.0.0",
        "name": "Workshop Example", "environment": "*",
        "entrypoints": {"main": ["workshop.Example"]},
        "depends": {"fabricloader": ">=0.15.0"}
    });
    JavaProject {
        id: "workshop_example".into(), name: "Workshop Example".into(),
        entrypoint: "workshop.Example".into(),
        sources: vec![SourcePreview { path: "workshop/Example.java".into(), content: "package workshop;\n\nimport net.fabricmc.api.ModInitializer;\n\npublic class Example implements ModInitializer {\n    @Override public void onInitialize() {}\n}\n".into() }],
        bytecode_only: false, metadata, resources: BTreeMap::new(), original_classes: BTreeSet::new(), original_bytecode: BTreeMap::new(),
    }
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

/// Build only from supplied sources. The caller must independently verify the
/// JDK and official loader JAR and the selected Minecraft/Java compatibility.
/// This compiles code; it does not launch Minecraft or test the mod in-game.
pub fn build(
    project: &JavaProject,
    sources: &[SourcePreview],
    minecraft: &str,
    javac: &std::path::Path,
    loader_jar: &std::path::Path,
    java_major: u32,
) -> Result<Vec<u8>> {
    build_impl(
        project, sources, minecraft, javac, loader_jar, java_major, None,
    )
}

/// Compile against a pinned official or intermediary Minecraft classpath.
pub fn build_with_minecraft(
    project: &JavaProject,
    sources: &[SourcePreview],
    javac: &std::path::Path,
    loader_jar: &std::path::Path,
    classpath: &crate::java_workshop_classpath::MinecraftClasspath,
) -> Result<Vec<u8>> {
    build_impl(
        project,
        sources,
        classpath.version(),
        javac,
        loader_jar,
        classpath.java_major(),
        Some(classpath),
    )
}

fn build_impl(
    project: &JavaProject,
    sources: &[SourcePreview],
    minecraft: &str,
    javac: &std::path::Path,
    loader_jar: &std::path::Path,
    java_major: u32,
    minecraft_classpath: Option<&crate::java_workshop_classpath::MinecraftClasspath>,
) -> Result<Vec<u8>> {
    use crate::error::IoContext;
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    if sources.is_empty() {
        return Err(invalid(
            "Select Java sources before building; bytecode is not source code",
        ));
    }
    validate_sources(sources)?;
    if minecraft.is_empty()
        || minecraft.len() > 64
        || !minecraft
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(invalid("Invalid Minecraft version"));
    }
    if !(8..=99).contains(&java_major) || !javac.is_absolute() || !loader_jar.is_absolute() {
        return Err(invalid(
            "A trusted absolute JDK, official loader JAR and Java version are required",
        ));
    }
    let javac = javac.canonicalize().at(javac)?;
    let loader_jar = loader_jar.canonicalize().at(loader_jar)?;
    if !javac.is_file() || !loader_jar.is_file() {
        return Err(invalid("JDK or Fabric loader JAR not found"));
    }
    let mut paths = vec![jdk_argument_path(&loader_jar)?];
    if let Some(classpath) = minecraft_classpath {
        paths.push(jdk_argument_path(classpath.checked_path()?)?);
    }
    let compiler_classpath =
        std::env::join_paths(paths).map_err(|e| invalid(format!("Invalid classpath: {e}")))?;
    let temp = BuildDir::new()?;
    let src = temp.0.join("src");
    let out = temp.0.join("classes");
    std::fs::create_dir(&src).at(&src)?;
    std::fs::create_dir(&out).at(&out)?;
    if !project.entrypoint.split('.').all(|part| {
        let mut bytes = part.bytes();
        bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'$'))
            && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
    }) {
        return Err(invalid("Invalid Fabric initializer class name"));
    }
    let probe_dir = temp.0.join("probe");
    std::fs::create_dir(&probe_dir).at(&probe_dir)?;
    let probe = probe_dir.join("__K0t1kProbe.java");
    std::fs::write(&probe, format!("final class __K0t1kProbe {{ static net.fabricmc.api.ModInitializer verify() throws Throwable {{ return new {}(); }} }}", project.entrypoint)).at(&probe)?;
    let mut files = vec![probe];
    for source in sources {
        let path = src.join(&source.path);
        let parent = path
            .parent()
            .ok_or_else(|| invalid("Invalid source path"))?;
        std::fs::create_dir_all(parent).at(parent)?;
        std::fs::write(&path, source.content.as_bytes()).at(&path)?;
        files.push(path);
    }
    let file_arguments = files
        .iter()
        .map(|path| jdk_argument_path(path))
        .collect::<Result<Vec<_>>>()?;
    let diagnostics = temp.0.join("diagnostics.txt");
    let output = std::fs::File::create(&diagnostics).at(&diagnostics)?;
    let output2 = output.try_clone().at(&diagnostics)?;
    let mut cmd = Command::new(&javac);
    cmd.env_clear()
        .current_dir(&temp.0)
        .args([
            "-J-Xmx256m",
            "-Xmaxerrs",
            "100",
            "-Xmaxwarns",
            "100",
            "-proc:none",
            "-implicit:none",
            "-encoding",
            "UTF-8",
            "--release",
        ])
        .arg(java_major.to_string())
        .arg("-classpath")
        .arg(&compiler_classpath)
        .arg("-sourcepath")
        .arg(jdk_argument_path(&src)?)
        .arg("-d")
        .arg(jdk_argument_path(&out)?)
        .args(&file_arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::from(output))
        .stderr(Stdio::from(output2));
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    let mut child = cmd.spawn().at(&javac)?;
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().at(&javac)? {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().at(&javac)?;
            child.wait().at(&javac)?;
            return Err(invalid("javac timed out after 60 seconds"));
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
            "javac failed: {}",
            String::from_utf8_lossy(&bytes)
        )));
    }
    let probe_class = out.join("__K0t1kProbe.class");
    std::fs::remove_file(&probe_class).at(&probe_class)?;
    let mut classes = BTreeMap::new();
    collect_classes(&out, &out, &mut classes)?;
    if classes
        .keys()
        .any(|name| name.starts_with("net/minecraft/") || name.starts_with("net/fabricmc/"))
    {
        return Err(invalid(
            "Project classes may not shadow Minecraft or Fabric classes",
        ));
    }
    let entry_class = format!("{}.class", project.entrypoint.replace('.', "/"));
    if !classes.contains_key(&entry_class) {
        return Err(invalid(
            "Compilation did not produce the Fabric initializer class",
        ));
    }
    if !project
        .original_classes
        .iter()
        .all(|name| classes.contains_key(name))
    {
        return Err(invalid(
            "Selected sources do not rebuild every original class; refusing to discard bytecode",
        ));
    }
    let mut metadata = project.metadata.clone();
    let object = metadata
        .as_object_mut()
        .ok_or_else(|| invalid("Invalid Fabric metadata"))?;
    let depends = object
        .entry("depends")
        .or_insert_with(|| serde_json::json!({}));
    let depends = depends
        .as_object_mut()
        .ok_or_else(|| invalid("Unsupported Fabric dependencies"))?;
    depends.insert("minecraft".into(), minecraft.into());
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    archive.start_file("fabric.mod.json", options)?;
    archive
        .write_all(&serde_json::to_vec(&metadata)?)
        .map_err(|e| invalid(e.to_string()))?;
    for (name, bytes) in project.resources.iter().chain(classes.iter()) {
        archive.start_file(name, options)?;
        archive
            .write_all(bytes)
            .map_err(|e| invalid(e.to_string()))?;
    }
    Ok(archive.finish()?.into_inner())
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
fn collect_classes(
    root: &std::path::Path,
    dir: &std::path::Path,
    classes: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    use crate::error::IoContext;
    for entry in std::fs::read_dir(dir).at(dir)? {
        let entry = entry.at(dir)?;
        let path = entry.path();
        let ty = entry.file_type().at(&path)?;
        if ty.is_dir() {
            collect_classes(root, &path, classes)?;
        } else if ty.is_file() {
            let name = path
                .strip_prefix(root)
                .map_err(|e| invalid(e.to_string()))?
                .to_str()
                .ok_or_else(|| invalid("Invalid compiled class path"))?
                .replace('\\', "/");
            if !safe_archive_path(&name) || !name.ends_with(".class") || classes.len() >= 4096 {
                return Err(invalid("Unexpected compiled output"));
            }
            let data = std::fs::read(&path).at(&path)?;
            if data.len() > 8 * 1024 * 1024
                || classes.values().map(Vec::len).sum::<usize>() + data.len() > 32 * 1024 * 1024
            {
                return Err(invalid("Compiled output exceeds size limit"));
            }
            classes.insert(name, data);
        } else {
            return Err(invalid("Unexpected compiled output"));
        }
    }
    Ok(())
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
        let files = (0..5)
            .map(|i| source(&format!("A{i}.java"), &"x".repeat(MAX_FILE_BYTES)))
            .collect();
        assert!(matches!(
            SourceSet::new(files),
            Err(SourceError::TotalTooLarge)
        ));
    }
}
