//! A session-local, bounded snapshot. Imported binary data stays in ZIP entries, never JSON arrays.
use super::*;
use k0t1k_core::workshop_runner::GradleRuntime;
use std::io::{Read, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;

const FILE: &str = "workshop.zip";
const MAX_ARCHIVE: u64 = 700 * 1024 * 1024;
const MAX_META: u64 = 96 * 1024 * 1024;
const MAX_PROJECT: u64 = 300 * 1024 * 1024;
const MAX_LIBRARIES: u64 = 256 * 1024 * 1024;
const MAX_KIT: u64 = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Meta {
    version: u8,
    managed_scaffold: bool,
    file_name: Option<String>,
    files: Vec<SourcePreview>,
    messages: Vec<SavedMessage>,
    changes: Vec<SourcePreview>,
    deletes: Vec<String>,
    diagnostics: Option<String>,
    target: SavedTarget,
    kit_names: Vec<String>,
    library_names: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedMessage {
    role: String,
    content: String,
    #[serde(default)]
    attachments: Vec<AttachmentInfo>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedTarget {
    loader: Loader,
    minecraft: String,
    loader_version: String,
    java_major: u32,
    fabric_api: Option<String>,
    loom_version: Option<String>,
    remap: Option<bool>,
    runtime: GradleRuntime,
}
fn invalid(message: &str) -> AppError {
    AppError::new(format!("Invalid workshop checkpoint: {message}"))
}
fn token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 96
        && value
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
        && !value.contains("..")
}
fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
}
fn library_name(name: &str) -> bool {
    name.split_once('/').is_some_and(|(dir, file)| {
        matches!(dir, "libs" | "mod-libs")
            && safe_name(file)
            && file.len() <= 220
            && !file.starts_with('.')
            && file.to_ascii_lowercase().ends_with(".jar")
    })
}
fn kit_name(name: &str) -> bool {
    matches!(
        name,
        "build.gradle"
            | "build.gradle.kts"
            | "settings.gradle"
            | "settings.gradle.kts"
            | "gradle.properties"
            | "gradle/forge-target.json"
    )
}
fn validate_meta(meta: &Meta, entries: usize) -> CommandResult<()> {
    let runtime_ok = match meta.target.loader {
        Loader::Fabric | Loader::Quilt => meta.target.runtime == GradleRuntime::Modern,
        Loader::NeoForge => matches!(
            meta.target.runtime,
            GradleRuntime::Modern | GradleRuntime::Gradle8Java21
        ),
        Loader::Forge => true,
    };
    if meta.version != 1
        || meta.messages.len() > MAX_TRANSCRIPT_MESSAGES
        || meta.kit_names.len() > 16
        || meta.library_names.len() > 128
        || !token(&meta.target.minecraft)
        || !token(&meta.target.loader_version)
        || !(8..=25).contains(&meta.target.java_major)
        || !runtime_ok
        || meta.target.fabric_api.as_ref().is_some_and(|v| !token(v))
        || meta.target.loom_version.as_ref().is_some_and(|v| !token(v))
        || meta.file_name.as_ref().is_some_and(|n| !safe_name(n))
        || meta
            .diagnostics
            .as_ref()
            .is_some_and(|d| d.len() > MAX_DIAGNOSTICS)
        || meta.kit_names.iter().any(|n| !kit_name(n))
        || meta.library_names.iter().any(|n| !library_name(n))
        || meta.messages.iter().any(|m| {
            !matches!(m.role.as_str(), "user" | "assistant")
                || m.attachments.len() > 2
                || m.attachments.iter().any(|a| !a.valid_checkpoint())
        })
        || entries != 2 + meta.kit_names.len() + meta.library_names.len()
    {
        return Err(invalid("invalid metadata"));
    }
    Ok(())
}
fn read_entry<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    limit: u64,
) -> CommandResult<Vec<u8>> {
    let mut file = zip.by_name(name)?;
    if file.is_dir() || file.size() > limit {
        return Err(invalid("entry exceeds limit"));
    }
    let mut data = Vec::new();
    (&mut file).take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(invalid("entry exceeds limit"));
    }
    Ok(data)
}
fn put<W: Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    name: &str,
    bytes: &[u8],
) -> CommandResult<()> {
    zip.start_file(
        name,
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )?;
    zip.write_all(bytes)?;
    Ok(())
}

pub(super) fn save(dir: &Path, draft: &Draft) -> CommandResult<()> {
    let target = draft.target.as_ref();
    let meta = Meta {
        version: 1,
        managed_scaffold: draft.managed_scaffold,
        file_name: draft.file_name.clone(),
        files: draft.files.previews(),
        messages: draft
            .messages
            .iter()
            .map(|m| SavedMessage {
                role: match m.message.role {
                    Role::System => "system",
                    Role::User => "user",
                    Role::Assistant => "assistant",
                }
                .into(),
                content: m.message.content.clone(),
                attachments: m.attachments.clone(),
            })
            .collect(),
        changes: draft.changes.clone(),
        deletes: draft.deletes.clone(),
        diagnostics: draft.diagnostics.clone(),
        target: SavedTarget {
            loader: target.loader,
            minecraft: target.minecraft.clone(),
            loader_version: target.loader_version.clone(),
            java_major: target.java_major,
            fabric_api: target.fabric_api.clone(),
            loom_version: target.loom_version.clone(),
            remap: target.remap,
            runtime: target.runtime,
        },
        kit_names: target.build_files.keys().cloned().collect(),
        library_names: draft.libraries.keys().cloned().collect(),
    };
    validate_meta(&meta, 2 + target.build_files.len() + draft.libraries.len())?;
    apply_to(&draft.files, &draft.changes, &draft.deletes)?;
    if target
        .build_files
        .values()
        .map(|b| b.len() as u64)
        .sum::<u64>()
        > MAX_KIT
        || draft
            .libraries
            .values()
            .map(|b| b.len() as u64)
            .sum::<u64>()
            > MAX_LIBRARIES
    {
        return Err(invalid("binary data exceeds limit"));
    }
    let json = serde_json::to_vec(&meta)?;
    if json.len() as u64 > MAX_META {
        return Err(invalid("conversation or source data exceeds limit"));
    }
    if draft.project_checkpoint.get().is_none() {
        let bytes = draft.project.checkpoint()?;
        if bytes.len() as u64 > MAX_PROJECT {
            return Err(invalid("original project exceeds limit"));
        }
        // The project is immutable for the lifetime of a draft; only sources and target change.
        draft.project_checkpoint.get_or_init(|| bytes);
    }
    let project = draft
        .project_checkpoint
        .get()
        .expect("checkpoint initialized");
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut zip = zip::ZipWriter::new(tmp.as_file_mut());
        put(&mut zip, "metadata.json", &json)?;
        put(&mut zip, "project.zip", &project)?;
        for (i, bytes) in target.build_files.values().enumerate() {
            put(&mut zip, &format!("kit/{i}"), bytes)?;
        }
        for (i, bytes) in draft.libraries.values().enumerate() {
            put(&mut zip, &format!("libraries/{i}"), bytes)?;
        }
        zip.finish()?;
    }
    if tmp.as_file().metadata()?.len() > MAX_ARCHIVE {
        return Err(invalid("archive exceeds limit"));
    }
    tmp.as_file().sync_all()?;
    tmp.persist(dir.join(FILE))
        .map_err(|e| AppError::new(format!("Cannot replace workshop checkpoint: {}", e.error)))?;
    Ok(())
}

pub(super) fn load(dir: &Path) -> CommandResult<Option<Draft>> {
    let path = dir.join(FILE);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || reparse
        || metadata.len() > MAX_ARCHIVE
    {
        return Err(invalid("not a bounded regular file"));
    }
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path)?)?;
    if zip.len() > 146 {
        return Err(invalid("too many entries"));
    }
    let meta: Meta = serde_json::from_slice(&read_entry(&mut zip, "metadata.json", MAX_META)?)?;
    validate_meta(&meta, zip.len())?;
    let project_bytes = read_entry(&mut zip, "project.zip", MAX_PROJECT)?;
    let project = JavaProject::from_checkpoint(&project_bytes)?;
    let project_checkpoint = OnceLock::from(project_bytes);
    let files = SourceSet::new(meta.files)?;
    apply_to(&files, &meta.changes, &meta.deletes)?;
    let mut messages = Vec::with_capacity(meta.messages.len());
    for m in meta.messages {
        if m.attachments.len() > 2 || m.attachments.iter().any(|a| !a.valid_checkpoint()) {
            return Err(invalid("invalid attachment metadata"));
        }
        let role = match m.role.as_str() {
            "user" => Role::User,
            "assistant" => Role::Assistant,
            _ => return Err(invalid("invalid message role")),
        };
        messages.push(WorkshopMessage {
            message: Message {
                role,
                content: m.content,
            },
            attachments: m.attachments,
        });
    }
    let mut build_files = BTreeMap::new();
    let mut kit_total = 0;
    for (i, name) in meta.kit_names.into_iter().enumerate() {
        let data = read_entry(&mut zip, &format!("kit/{i}"), MAX_KIT)?;
        kit_total += data.len() as u64;
        if kit_total > MAX_KIT || build_files.insert(name, data).is_some() {
            return Err(invalid("invalid development kit"));
        }
    }
    let mut libraries = BTreeMap::new();
    let mut library_total = 0;
    for (i, name) in meta.library_names.into_iter().enumerate() {
        let data = read_entry(&mut zip, &format!("libraries/{i}"), io::MAX_JAR as u64)?;
        let archive = zip::ZipArchive::new(std::io::Cursor::new(&data))?;
        if archive.is_empty() || archive.len() > 65536 {
            return Err(invalid("invalid library JAR"));
        }
        library_total += data.len() as u64;
        if library_total > MAX_LIBRARIES
            || libraries
                .keys()
                .any(|n: &String| n.eq_ignore_ascii_case(&name))
            || libraries.insert(name, Arc::new(data)).is_some()
        {
            return Err(invalid("invalid libraries"));
        }
    }
    let t = meta.target;
    let target = WorkshopTarget {
        loader: t.loader,
        minecraft: t.minecraft,
        loader_version: t.loader_version,
        java_major: t.java_major,
        fabric_api: t.fabric_api,
        loom_version: t.loom_version,
        remap: t.remap,
        runtime: t.runtime,
        build_files,
    };
    Ok(Some(Draft {
        project: Arc::new(project),
        project_checkpoint,
        workspace: Arc::new(GradleWorkspace::new()?),
        target: Arc::new(target),
        managed_scaffold: meta.managed_scaffold,
        file_name: meta.file_name,
        files,
        libraries,
        messages,
        changes: meta.changes,
        deletes: meta.deletes,
        artifact: None,
        candidate: None,
        diagnostics: meta.diagnostics,
    }))
}
