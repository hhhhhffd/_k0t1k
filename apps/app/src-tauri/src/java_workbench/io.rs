//! Only native picks, previously granted drops and a named instance's mods directory enter a draft.
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};

use k0t1k_core::java_workshop::{self as java, JavaProject, SourcePreview, SourceSet};
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

use super::Input;
use crate::error::{AppError, CommandResult};
use crate::state::AppState;

pub(super) const MAX_JAR: usize = 128 * 1024 * 1024;
fn regular(path: &Path) -> CommandResult<std::fs::Metadata> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(AppError::new(
            "Select a regular file or directory, not a link",
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(AppError::new(
                "Linked files and directories are not imported",
            ));
        }
    }
    Ok(meta)
}
// The configured instances root may itself be relocated. Never follow links beneath it
// when attaching an installed mod or placing an executable JAR into the selected instance.
pub(super) fn checked_game_dir(
    instances: &Path,
    id: &str,
    create_mods: bool,
) -> CommandResult<PathBuf> {
    if !matches!(
        (
            Path::new(id).components().next(),
            Path::new(id).components().count()
        ),
        (Some(Component::Normal(_)), 1)
    ) || id.contains(['/', '\\', ':'])
    {
        return Err(AppError::new("Invalid instance ID"));
    }
    let instance = instances.canonicalize()?.join(id);
    let game = instance.join("minecraft");
    let mods = game.join("mods");
    for path in [&instance, &game] {
        if !regular(path)?.is_dir() {
            return Err(AppError::new("Invalid instance game directory"));
        }
    }
    if create_mods
        && let Err(e) = std::fs::create_dir(&mods)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    if !regular(&mods)?.is_dir() {
        return Err(AppError::new("Missing mods directory"));
    }
    Ok(game)
}
pub(super) fn bounded_read(path: &Path, limit: usize) -> CommandResult<Vec<u8>> {
    let meta = regular(path)?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(AppError::new(
            "File is not a regular file or exceeds the import size limit",
        ));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(AppError::new("File exceeds the import size limit"));
    }
    Ok(bytes)
}
fn basename(path: &Path) -> CommandResult<String> {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(str::to_owned)
        .ok_or_else(|| AppError::new("Invalid filename"))
}
fn jar_name(path: &Path) -> CommandResult<String> {
    let name = basename(path)?;
    if name.len() > 220
        || !name.to_ascii_lowercase().ends_with(".jar")
        || name.starts_with('.')
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
    {
        return Err(AppError::new("Choose a .jar file"));
    }
    Ok(name)
}

pub(super) async fn open_input(
    app: AppHandle,
    state: &AppState,
    input: Input,
    loader: k0t1k_core::content::Loader,
    minecraft: &str,
    loader_version: &str,
) -> CommandResult<Option<(JavaProject, Option<String>)>> {
    match input {
        Input::New { id, name } => Ok(Some((
            java::create_project_for(loader, &id, &name, minecraft, loader_version)?,
            None,
        ))),
        Input::Installed {
            instance_id,
            file_name,
        } => {
            let id = crate::content::instance_of(state, &instance_id).await?.id;
            let instances = state.paths.instances_dir();
            tokio::task::spawn_blocking(move || -> CommandResult<_> {
                let name = file_name.strip_suffix(".disabled").unwrap_or(&file_name);
                if jar_name(Path::new(name))? != name {
                    return Err(AppError::new("Expected a mod filename"));
                }
                let root = checked_game_dir(&instances, &id, false)?;
                let bytes = bounded_read(&root.join("mods").join(&file_name), MAX_JAR)?;
                Ok(Some((java::inspect_jar(&bytes)?, Some(file_name))))
            })
            .await?
        }
        Input::PickJar {
            expected_name,
            granted_path,
        } => {
            tokio::task::spawn_blocking(move || -> CommandResult<_> {
                if let Some(path) = granted_path.as_deref() {
                    let name = jar_name(path)?;
                    if Some(name.as_str()) != expected_name.as_deref() {
                        return Err(AppError::new("The migration source changed"));
                    }
                    if let Some(bytes) = crate::migrator_runtime::read_granted_jar(path, MAX_JAR)? {
                        return Ok(Some((java::inspect_jar(&bytes)?, Some(name))));
                    }
                }
                let mut picker = app.dialog().file().add_filter("Minecraft mod", &["jar"]);
                if let Some(name) = &expected_name {
                    picker = picker.set_file_name(name);
                }
                let Some(chosen) = picker.blocking_pick_file() else {
                    return Ok(None);
                };
                let path = chosen.into_path()?;
                let name = jar_name(&path)?;
                if expected_name
                    .as_ref()
                    .is_some_and(|expected| expected != &name)
                {
                    return Err(AppError::new(
                        "Select the JAR named in the migration request",
                    ));
                }
                Ok(Some((
                    java::inspect_jar(&bounded_read(&path, MAX_JAR)?)?,
                    Some(name),
                )))
            })
            .await?
        }
        Input::PickProject => {
            tokio::task::spawn_blocking(move || -> CommandResult<_> {
                let Some(folder) = app.dialog().file().blocking_pick_folder() else {
                    return Ok(None);
                };
                let root = folder.into_path()?;
                Ok(Some((
                    java::import_gradle_project(&root)?,
                    Some(basename(&root)?),
                )))
            })
            .await?
        }
    }
}

pub(super) fn read_sources(root: &Path) -> CommandResult<Vec<SourcePreview>> {
    regular(root)?;
    let root = root.canonicalize()?;
    let mut pending = vec![root.clone()];
    let mut files = vec![];
    let mut total = 0;
    let mut visited = 0;
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir)? {
            visited += 1;
            if visited > 16384 {
                return Err(AppError::new(
                    "Choose a Java source root, or attach the Gradle project instead",
                ));
            }
            let path = entry?.path();
            if basename(&path)?.starts_with('.') {
                continue;
            }
            let meta = regular(&path)?;
            if meta.is_dir() {
                pending.push(path);
                continue;
            }
            if !meta.is_file() || path.extension().and_then(|s| s.to_str()) != Some("java") {
                continue;
            }
            let bytes = bounded_read(&path, java::MAX_FILE_BYTES)?;
            total += bytes.len();
            if total > java::MAX_TOTAL_BYTES || files.len() >= java::MAX_FILES {
                return Err(AppError::new(
                    "Source tree exceeds the workshop import budget",
                ));
            }
            let relative = path
                .strip_prefix(&root)?
                .to_str()
                .ok_or_else(|| AppError::new("Invalid source filename"))?
                .replace('\\', "/");
            files.push(SourcePreview {
                path: format!("src/main/java/{relative}"),
                content: String::from_utf8(bytes)?,
            });
        }
    }
    if files.is_empty() {
        return Err(AppError::new("No Java sources in this folder"));
    }
    Ok(SourceSet::new(files)?.previews())
}

pub(super) async fn pick_library(
    app: AppHandle,
    mod_dependency: bool,
) -> CommandResult<Option<(String, Vec<u8>)>> {
    tokio::task::spawn_blocking(move || -> CommandResult<_> {
        let Some(selected) = app
            .dialog()
            .file()
            .add_filter("Java library", &["jar"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = selected.into_path()?;
        let name = jar_name(&path)?;
        let data = bounded_read(&path, MAX_JAR)?;
        let archive = zip::ZipArchive::new(Cursor::new(&data))?;
        if archive.is_empty() || archive.len() > 65536 {
            return Err(AppError::new("Not a usable JAR library"));
        }
        let folder = if mod_dependency { "mod-libs" } else { "libs" };
        Ok(Some((format!("{folder}/{name}"), data)))
    })
    .await?
}

pub(super) async fn save(
    app: AppHandle,
    name: String,
    ext: &'static str,
    data: Vec<u8>,
) -> CommandResult<bool> {
    tokio::task::spawn_blocking(move || -> CommandResult<_> {
        let Some(chosen) = app
            .dialog()
            .file()
            .set_file_name(name)
            .add_filter(ext, &[ext])
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = chosen.into_path()?;
        if path
            .extension()
            .and_then(|s| s.to_str())
            .is_none_or(|s| !s.eq_ignore_ascii_case(ext))
        {
            return Err(AppError::new(format!("Choose a new .{ext} filename")));
        }
        let parent = path
            .parent()
            .ok_or_else(|| AppError::new("Invalid destination"))?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(&data)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path)?;
        Ok(true)
    })
    .await?
}
pub(super) fn zip_project(files: BTreeMap<String, Vec<u8>>) -> CommandResult<Vec<u8>> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in files {
        archive.start_file(name, options)?;
        archive.write_all(&data)?;
    }
    Ok(archive.finish()?.into_inner())
}

// Vineflower is the sole host Java subprocess. Its verified tool JAR interprets the selected mod as data.
pub(super) async fn pick_decompiler_java(
    app: AppHandle,
    current: Option<PathBuf>,
) -> CommandResult<Option<PathBuf>> {
    if current.is_some() {
        return Ok(current);
    }
    tokio::task::spawn_blocking(move || {
        let Some(folder) = app
            .dialog()
            .file()
            .set_title("Select an installed JDK to run the local decompiler")
            .blocking_pick_folder()
        else {
            return Ok(None);
        };
        let home = folder.into_path()?.canonicalize()?;
        let bin = home
            .join("bin")
            .join(if cfg!(windows) { "java.exe" } else { "java" });
        if !home.join("release").is_file() || !bin.is_file() {
            return Err(AppError::new(
                "Select a JDK home containing release and bin/java",
            ));
        }
        Ok(Some(bin.canonicalize()?))
    })
    .await?
}
