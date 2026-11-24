//! Gallery of existing screenshots and videos. Paths are derived only from known sources.
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use base64::{Engine, engine::general_purpose::STANDARD};
use k0t1k_core::error::{Error, IoContext};
use tauri::ipc::{InvokeBody, Request};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::error::{AppError, CommandResult, blocking};
use crate::state::AppState;
use crate::worlds::game_dir;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaSource {
    Screenshots,
    Videos,
    Recordings,
    SharedScreenshots,
    SharedVideos,
}

impl MediaSource {
    fn folder(self) -> &'static str {
        match self {
            Self::Screenshots | Self::SharedScreenshots => "screenshots",
            Self::Videos | Self::SharedVideos => "videos",
            Self::Recordings => "recordings",
        }
    }
    fn shared(self) -> bool {
        matches!(self, Self::SharedScreenshots | Self::SharedVideos)
    }
    fn image(self) -> bool {
        matches!(self, Self::Screenshots | Self::SharedScreenshots)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaItem {
    file_name: String,
    path: String,
    size: u64,
    modified: u64,
    instance_id: Option<String>,
    instance_name: Option<String>,
    source: MediaSource,
    kind: &'static str,
}

fn valid_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
        && !name.ends_with(['.', ' '])
}

fn valid_extension(path: &Path, source: MediaSource) -> bool {
    let allowed: &[&str] = if source.image() {
        &["png", "jpg", "jpeg"]
    } else {
        &["mp4", "webm", "mkv", "mov", "avi", "m4v"]
    };
    path.extension()
        .is_some_and(|ext| allowed.iter().any(|v| ext.eq_ignore_ascii_case(v)))
}

fn link_like(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 { return true; }
    }
    metadata.file_type().is_symlink()
}

// A linked source folder is accepted only when it resolves to the corresponding shared folder.
pub(crate) fn validated_folder(folder: &Path, shared: &Path) -> k0t1k_core::Result<Option<PathBuf>> {
    let metadata = match std::fs::symlink_metadata(folder) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).at(folder),
    };
    let linked = link_like(&metadata);
    if !metadata.is_dir() && !linked {
        return Ok(None);
    }
    // A normal media directory must not inherit a redirect from a replaced game/shared folder.
    if folder.parent().is_some_and(|parent| std::fs::symlink_metadata(parent).is_ok_and(|m| link_like(&m))) {
        return Ok(None);
    }
    let canonical = std::fs::canonicalize(folder).at(folder)?;
    if linked {
        // The shared directory itself must not redirect to an arbitrary location.
        if folder == shared
            || !std::fs::symlink_metadata(shared)
                .is_ok_and(|m| m.is_dir() && !link_like(&m))
            || std::fs::canonicalize(shared).ok().as_ref() != Some(&canonical)
        {
            return Ok(None);
        }
    }
    Ok(Some(canonical))
}

fn scan_folder(
    folder: &Path,
    shared: &Path,
    source: MediaSource,
    instance: Option<(&str, &str)>,
    seen: &mut HashSet<PathBuf>,
) -> k0t1k_core::Result<Vec<MediaItem>> {
    let Some(folder) = validated_folder(folder, shared)? else {
        return Ok(Vec::new());
    };
    if !seen.insert(folder.clone()) {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    for entry in std::fs::read_dir(&folder).at(&folder)? {
        let entry = entry.at(&folder)?;
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !valid_name(name)
            || !valid_extension(&path, source)
            || !entry.file_type().at(&path)?.is_file()
        {
            continue;
        }
        let metadata = entry.metadata().at(&path)?;
        let modified = metadata
            .modified()
            .at(&path)?
            .duration_since(UNIX_EPOCH)
            .map_or(0, |v| v.as_millis() as u64);
        items.push(MediaItem {
            file_name: name.to_owned(),
            path: path.to_string_lossy().into_owned(),
            size: metadata.len(),
            modified,
            instance_id: instance.map(|i| i.0.to_owned()),
            instance_name: instance.map(|i| i.1.to_owned()),
            source,
            kind: if source.image() { "image" } else { "video" },
        });
    }
    Ok(items)
}

#[tauri::command]
pub async fn list_media(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<Vec<MediaItem>> {
    let manager = state.instances.clone();
    let paths = state.paths.clone();
    let items = blocking(move || {
        let list = manager.list()?;
        if !list.errors.is_empty() {
            tracing::warn!("skipping {} unreadable instance(s) in the gallery", list.errors.len());
        }
        let shared = paths.shared_dir();
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for source in [MediaSource::SharedScreenshots, MediaSource::SharedVideos] {
            let folder = shared.join(source.folder());
            result.extend(scan_folder(&folder, &folder, source, None, &mut seen)?);
        }
        for instance in list.instances {
            let game = instance.game_dir(&paths);
            for source in [
                MediaSource::Screenshots,
                MediaSource::Videos,
                MediaSource::Recordings,
            ] {
                result.extend(scan_folder(
                    &game.join(source.folder()),
                    &shared.join(source.folder()),
                    source,
                    Some((&instance.id, &instance.name)),
                    &mut seen,
                )?);
            }
        }
        result.sort_by(|a, b| {
            b.modified
                .cmp(&a.modified)
                .then_with(|| a.file_name.cmp(&b.file_name))
        });
        Ok(result)
    })
    .await?;
    for item in &items {
        app.asset_protocol_scope().allow_file(&item.path)?;
    }
    Ok(items)
}

async fn source_folder(
    state: &AppState,
    source: MediaSource,
    instance_id: Option<String>,
) -> CommandResult<PathBuf> {
    if source.shared() {
        if instance_id.is_some() {
            return Err(AppError::new("shared media must not have an instance"));
        }
        Ok(state.paths.shared_dir().join(source.folder()))
    } else {
        let id = instance_id.ok_or_else(|| AppError::new("instance is required"))?;
        Ok(game_dir(state, &id).await?.join(source.folder()))
    }
}

pub(crate) async fn media_path(
    state: &AppState,
    source: MediaSource,
    instance_id: Option<String>,
    file_name: String,
) -> CommandResult<PathBuf> {
    if !valid_name(&file_name) || !valid_extension(Path::new(&file_name), source) {
        return Err(AppError::new("invalid media file name"));
    }
    let folder = source_folder(state, source, instance_id).await?;
    let shared = state.paths.shared_dir().join(source.folder());
    blocking(move || {
        let folder = validated_folder(&folder, &shared)?
            .ok_or_else(|| Error::Other("invalid media folder".into()))?;
        let path = folder.join(file_name);
        let metadata = std::fs::symlink_metadata(&path).at(&path)?;
        if !metadata.is_file() || link_like(&metadata) {
            return Err(Error::Other("invalid media file".into()));
        }
        Ok(path)
    })
    .await
}

const MAX_EDIT_PIXELS: u64 = 24_000_000;
const MAX_PNG_BYTES: usize = 32 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EditSource {
    source: MediaSource,
    instance_id: Option<String>,
    file_name: String,
}

#[derive(Deserialize)]
struct ImageSize {
    width: u32,
    height: u32,
}

fn binary_args<T: serde::de::DeserializeOwned>(request: &Request<'_>) -> CommandResult<T> {
    let header = request.headers().get("x-args").ok_or_else(|| AppError::new("missing arguments"))?;
    STANDARD.decode(header.as_bytes()).ok().and_then(|json| serde_json::from_slice(&json).ok())
        .ok_or_else(|| AppError::new("bad arguments"))
}

fn valid_size(width: u32, height: u32) -> bool {
    width > 0 && height > 0 && width <= 32768 && height <= 32768
        && u64::from(width) * u64::from(height) <= MAX_EDIT_PIXELS
}

fn valid_png(bytes: &[u8]) -> bool {
    if bytes.len() < 45 || bytes.len() > MAX_PNG_BYTES || &bytes[..8] != b"\x89PNG\r\n\x1a\n"
        || &bytes[8..16] != b"\0\0\0\rIHDR" { return false; }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    let depth = bytes[24];
    let color = bytes[25];
    if !valid_size(width, height)
        || !match color { 0 => matches!(depth, 1 | 2 | 4 | 8 | 16), 2 | 4 | 6 => matches!(depth, 8 | 16), 3 => matches!(depth, 1 | 2 | 4 | 8), _ => false }
        || bytes[26] != 0 || bytes[27] != 0 || bytes[28] > 1 { return false; }
    let mut pos = 33;
    let mut idat = false;
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        let Some(end) = pos.checked_add(12).and_then(|p| p.checked_add(len)) else { return false; };
        if end > bytes.len() { return false; }
        match &bytes[pos + 4..pos + 8] {
            b"IDAT" => idat = true,
            b"IEND" => return idat && len == 0 && end == bytes.len() && &bytes[pos + 8..end] == b"\xaeB`\x82",
            b"IHDR" => return false,
            _ => {}
        }
        pos = end;
    }
    false
}

fn safe_image_dimensions(bytes: &[u8]) -> bool {
    if bytes.len() >= 24 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" && &bytes[8..16] == b"\0\0\0\rIHDR" {
        return valid_size(u32::from_be_bytes(bytes[16..20].try_into().unwrap()), u32::from_be_bytes(bytes[20..24].try_into().unwrap()));
    }
    if !bytes.starts_with(&[0xff, 0xd8]) { return false; }
    let mut pos = 2;
    while pos < bytes.len() {
        if bytes[pos] != 0xff { return false; }
        while pos < bytes.len() && bytes[pos] == 0xff { pos += 1; }
        if pos >= bytes.len() { return false; }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xd9 || marker == 0xda { return false; }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) { continue; }
        if pos + 2 > bytes.len() { return false; }
        let len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if len < 2 || pos + len > bytes.len() { return false; }
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            if len < 8 { return false; }
            let height = u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]) as u32;
            let width = u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]) as u32;
            return valid_size(width, height);
        }
        pos += len;
    }
    false
}

#[tauri::command]
pub async fn read_media_for_edit(state: State<'_, AppState>, source: MediaSource, instance_id: Option<String>, file_name: String) -> CommandResult<tauri::ipc::Response> {
    if !source.image() { return Err(AppError::new("only screenshots can be edited")); }
    let path = media_path(&state, source, instance_id, file_name).await?;
    let bytes = blocking(move || {
        const LIMIT: u64 = 32 * 1024 * 1024;
        let file = std::fs::File::open(&path).at(&path)?;
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes).at(&path)?;
        if bytes.len() as u64 > LIMIT || !safe_image_dimensions(&bytes) {
            return Err(Error::Other("invalid or oversized image".into()));
        }
        Ok(bytes)
    }).await?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn export_media_edit(state: State<'_, AppState>, request: Request<'_>) -> CommandResult<String> {
    let args: EditSource = binary_args(&request)?;
    if !args.source.image() { return Err(AppError::new("only screenshots can be edited")); }
    let InvokeBody::Raw(bytes) = request.body() else { return Err(AppError::new("expected PNG bytes")); };
    if !valid_png(bytes) { return Err(AppError::new("invalid or oversized PNG")); }
    let path = media_path(&state, args.source, args.instance_id, args.file_name).await?;
    let bytes = bytes.clone();
    blocking(move || {
        let stem = path.file_stem().and_then(|s| s.to_str()).ok_or_else(|| Error::Other("invalid media name".into()))?;
        // Leave room for the suffix and the filesystem's 255-byte component limit.
        let stem: String = stem.chars().scan(0, |used, ch| { *used += ch.len_utf8(); (*used <= 210).then_some(ch) }).collect();
        for n in 0..10_000 {
            let name = if n == 0 { format!("{stem} (edited).png") } else { format!("{stem} (edited {n}).png") };
            let dest = path.with_file_name(&name);
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&dest) {
                Ok(mut file) => {
                    if let Err(error) = file.write_all(&bytes) {
                        drop(file);
                        std::fs::remove_file(&dest).at(&dest)?;
                        return Err(error).at(&dest);
                    }
                    return Ok(name);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e).at(&dest),
            }
        }
        Err(Error::Other("too many edited copies".into()))
    }).await
}

#[tauri::command]
pub async fn copy_edited_image(window: tauri::WebviewWindow, request: Request<'_>) -> CommandResult<()> {
    let size: ImageSize = binary_args(&request)?;
    let InvokeBody::Raw(bytes) = request.body() else { return Err(AppError::new("expected RGBA bytes")); };
    if !valid_size(size.width, size.height) || bytes.len() as u64 != u64::from(size.width) * u64::from(size.height) * 4 {
        return Err(AppError::new("invalid image dimensions or RGBA length"));
    }
    #[cfg(windows)]
    {
        let bytes = bytes.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let owner = window.clone();
        window.run_on_main_thread(move || {
            let result = owner.hwnd().map_err(|e| e.to_string()).and_then(|hwnd| crate::media_windows::clipboard_image(hwnd.0 as _, &bytes, size.width, size.height));
            let _ = tx.send(result);
        })?;
        rx.await.map_err(|_| AppError::new("native image clipboard failed"))?.map_err(AppError::new)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        Err(AppError::new("native image clipboard is only available on Windows"))
    }
}

#[tauri::command]
pub async fn open_media(
    app: AppHandle,
    state: State<'_, AppState>,
    source: MediaSource,
    instance_id: Option<String>,
    file_name: String,
) -> CommandResult<()> {
    let path = media_path(&state, source, instance_id, file_name).await?;
    app.opener().open_path(path.display().to_string(), None::<&str>)?;
    Ok(())
}

#[tauri::command]
pub async fn open_media_with(
    window: tauri::WebviewWindow, state: State<'_, AppState>, source: MediaSource,
    instance_id: Option<String>, file_name: String,
) -> CommandResult<()> {
    let path = media_path(&state, source, instance_id, file_name).await?;
    native_action(window, path, None).await
}

#[tauri::command]
pub async fn copy_media_file(
    window: tauri::WebviewWindow, state: State<'_, AppState>, source: MediaSource,
    instance_id: Option<String>, file_name: String, cut: bool,
) -> CommandResult<()> {
    let path = media_path(&state, source, instance_id, file_name).await?;
    native_action(window, path, Some(cut)).await
}

#[cfg(windows)]
async fn native_action(window: tauri::WebviewWindow, path: PathBuf, cut: Option<bool>) -> CommandResult<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let owner = window.clone();
    window.run_on_main_thread(move || {
        let result = owner.hwnd().map_err(|e| e.to_string()).and_then(|hwnd| {
            let hwnd = hwnd.0 as _;
            match cut {
                Some(cut) => crate::media_windows::clipboard(hwnd, &path, cut),
                None => crate::media_windows::open_with(hwnd, &path),
            }
        });
        let _ = tx.send(result);
    })?;
    rx.await.map_err(|_| AppError::new("native media action failed"))?
        .map_err(AppError::new)
}

#[cfg(not(windows))]
async fn native_action(_window: tauri::WebviewWindow, _path: PathBuf, _cut: Option<bool>) -> CommandResult<()> {
    Err(AppError::new("native media action is only available on Windows"))
}

#[tauri::command]
pub async fn reveal_media(
    state: State<'_, AppState>, source: MediaSource, instance_id: Option<String>, file_name: String,
) -> CommandResult<()> {
    let path = media_path(&state, source, instance_id, file_name).await?;
    tauri_plugin_opener::reveal_item_in_dir(path)?;
    Ok(())
}

#[tauri::command]
pub async fn delete_media(
    state: State<'_, AppState>, source: MediaSource, instance_id: Option<String>, file_name: String,
) -> CommandResult<()> {
    let path = media_path(&state, source, instance_id, file_name).await?;
    blocking(move || std::fs::remove_file(&path).at(&path)).await
}

#[tauri::command]
pub async fn rename_media(
    state: State<'_, AppState>, source: MediaSource, instance_id: Option<String>, file_name: String, new_name: String,
) -> CommandResult<()> {
    if !valid_name(&new_name) || !valid_extension(Path::new(&new_name), source) {
        return Err(AppError::new("invalid media file name"));
    }
    let path = media_path(&state, source, instance_id, file_name).await?;
    blocking(move || rename_no_clobber(&path, &new_name)).await
}

fn rename_no_clobber(path: &Path, new_name: &str) -> k0t1k_core::Result<()> {
    let destination = path.with_file_name(new_name);
    // Creating a hard link fails atomically if the destination already exists.
    std::fs::hard_link(path, &destination).at(&destination)?;
    if let Err(error) = std::fs::remove_file(path) {
        std::fs::remove_file(&destination).at(&destination)?;
        return Err(error).at(path);
    }
    Ok(())
}

#[tauri::command]
pub async fn open_media_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    source: MediaSource,
) -> CommandResult<()> {
    if !source.shared() {
        return Err(AppError::new("only shared folders can be opened here"));
    }
    let folder = state.paths.shared_dir().join(source.folder());
    let target = folder.clone();
    blocking(move || std::fs::create_dir_all(&target).at(&target)).await?;
    let folder =
        validated_folder(&folder, &folder)?.ok_or_else(|| AppError::new("invalid media folder"))?;
    app.opener()
        .open_path(folder.display().to_string(), None::<&str>)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rename_does_not_overwrite_existing_files() {
        let dir = std::env::temp_dir().join(format!("k0t1k-media-rename-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("source.png");
        let destination = dir.join("destination.png");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&destination, b"destination").unwrap();
        assert!(rename_no_clobber(&source, "destination.png").is_err());
        assert_eq!(std::fs::read(&source).unwrap(), b"source");
        assert_eq!(std::fs::read(&destination).unwrap(), b"destination");
        rename_no_clobber(&source, "renamed.png").unwrap();
        assert!(!source.exists());
        assert_eq!(std::fs::read(dir.join("renamed.png")).unwrap(), b"source");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn edit_dimensions_and_signatures_are_bounded() {
        assert!(valid_size(6000, 4000));
        assert!(!valid_size(6001, 4000));
        assert!(!valid_size(0, 1));
        let mut png = vec![0u8; 57];
        png[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        png[16..20].copy_from_slice(&640u32.to_be_bytes());
        png[20..24].copy_from_slice(&480u32.to_be_bytes());
        png[24] = 8;
        png[25] = 6;
        png[37..41].copy_from_slice(b"IDAT");
        png[45..].copy_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
        assert!(valid_png(&png));
        assert!(safe_image_dimensions(&png));
        png[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(!valid_png(&png));
        assert!(!safe_image_dimensions(&png));
        let jpeg = [0xff, 0xd8, 0xff, 0xc0, 0, 8, 8, 0, 10, 0, 20, 1];
        assert!(safe_image_dimensions(&jpeg));
        assert!(!safe_image_dimensions(&jpeg[..9]));
    }

    #[test]
    fn formats_names_and_duplicate_folders() {
        assert!(valid_name("image.png"));
        assert!(!valid_name("../image.png"));
        assert!(!valid_name("sub\\image.png"));
        assert!(valid_extension(Path::new("a.MP4"), MediaSource::Recordings));
        assert!(!valid_extension(
            Path::new("a.mcpr"),
            MediaSource::Recordings
        ));
        let dir = std::env::temp_dir().join(format!("k0t1k-media-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), b"a").unwrap();
        std::fs::write(dir.join("b.mcpr"), b"b").unwrap();
        let mut seen = HashSet::new();
        assert_eq!(
            scan_folder(&dir, &dir, MediaSource::SharedScreenshots, None, &mut seen)
                .unwrap()
                .len(),
            1
        );
        assert!(
            scan_folder(&dir, &dir, MediaSource::Screenshots, None, &mut seen)
                .unwrap()
                .is_empty()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
