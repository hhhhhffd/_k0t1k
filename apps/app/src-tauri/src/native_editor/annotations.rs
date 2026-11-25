use std::{
    fs::{self, OpenOptions},
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::super::{MAX_BYTES, MAX_PIXELS};
use super::{EditDocument, MAX_REQUEST};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StoredEdit {
    source_revision: String,
    pub edit: Value,
    pub edited_at: u64,
}

struct Source {
    revision: String,
    width: u32,
    height: u32,
}

fn identity(path: &Path) -> Result<Source, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let before = file.metadata().map_err(|e| e.to_string())?;
    if before.len() > MAX_BYTES {
        return Err("Image exceeds the 32 MiB limit".into());
    }
    let created = before.created().map_err(|e| e.to_string())?;
    let modified = before.modified().map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    (&file)
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Image exceeds the 32 MiB limit".into());
    }
    let after = file.metadata().map_err(|e| e.to_string())?;
    if before.len() != after.len()
        || Some(modified) != after.modified().ok()
        || Some(created) != after.created().ok()
    {
        return Err("Screenshot changed while reading".into());
    }
    let format = image::guess_format(&bytes).map_err(|e| format!("Invalid image: {e}"))?;
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
        return Err("Only PNG and JPEG are supported".into());
    }
    let (width, height) = image::ImageReader::with_format(Cursor::new(&bytes), format)
        .into_dimensions()
        .map_err(|e| format!("Invalid image: {e}"))?;
    if width == 0
        || height == 0
        || width > 8192
        || height > 8192
        || u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        return Err("Image exceeds the editor size limit".into());
    }
    let mut hash = Sha256::new();
    hash.update(b"screenshot-annotations-v1\0");
    for time in [created, modified] {
        let duration = time.duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?;
        hash.update(duration.as_secs().to_le_bytes());
        hash.update(duration.subsec_nanos().to_le_bytes());
    }
    hash.update(&bytes);
    Ok(Source {
        revision: hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        width,
        height,
    })
}

fn storage_path(root: &Path, revision: &str) -> PathBuf {
    root.join("screenshot-annotations")
        .join(format!("{revision}.json"))
}

fn validate(edit: &Value, source: &Source) -> Result<(), String> {
    if serde_json::to_vec(edit).map_err(|e| e.to_string())?.len() > MAX_REQUEST {
        return Err("Edit too large".into());
    }
    let edit: EditDocument = serde_json::from_value(edit.clone()).map_err(|e| e.to_string())?;
    edit.validate_dimensions(source.width, source.height)
}

pub(super) fn load(root: &Path, path: &Path) -> Result<(String, Option<StoredEdit>), String> {
    let source = identity(path)?;
    let file = match fs::File::open(storage_path(root, &source.revision)) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((source.revision, None)),
        Err(e) => return Err(e.to_string()),
    };
    let mut data = Vec::new();
    file.take((MAX_REQUEST + 8192) as u64)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() >= MAX_REQUEST + 8192 {
        return Err("Stored edit too large".into());
    }
    let stored: StoredEdit = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    if stored.source_revision != source.revision {
        return Err("Stored edit source mismatch".into());
    }
    validate(&stored.edit, &source)?;
    Ok((source.revision, Some(stored)))
}

pub(super) fn save(
    root: &Path,
    path: &Path,
    source_revision: &str,
    edit: Value,
) -> Result<u64, String> {
    let source = identity(path)?;
    if source.revision != source_revision {
        return Err("Screenshot changed since annotations were loaded".into());
    }
    validate(&edit, &source)?;
    let edited_at = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis(),
    )
    .map_err(|e| e.to_string())?;
    let stored = StoredEdit {
        source_revision: source.revision.clone(),
        edit,
        edited_at,
    };
    let data = serde_json::to_vec(&stored).map_err(|e| e.to_string())?;
    let target = storage_path(root, &source.revision);
    let dir = target.parent().ok_or("Invalid metadata path")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut temp;
    let temp_path = loop {
        let candidate = dir.join(format!(
            ".{}.{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                temp = file;
                break candidate;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    };
    let result = (|| {
        temp.write_all(&data).map_err(|e| e.to_string())?;
        temp.sync_all().map_err(|e| e.to_string())?;
        drop(temp);
        fs::rename(&temp_path, &target).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result?;
    Ok(edited_at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trip_and_replaced_media() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("original.png");
        image::RgbaImage::new(8, 6).save(&image).unwrap();
        let mut original = fs::read(&image).unwrap();
        original.push(0);
        fs::write(&image, &original).unwrap();
        let edit = json!({"crop": {"x": 0, "y": 0, "width": 8, "height": 6}, "marks": []});
        let (revision, saved) = load(dir.path(), &image).unwrap();
        assert!(saved.is_none());
        let timestamp = save(dir.path(), &image, &revision, edit.clone()).unwrap();
        let renamed = dir.path().join("renamed.png");
        fs::rename(&image, &renamed).unwrap();
        let (renamed_revision, stored) = load(dir.path(), &renamed).unwrap();
        assert_eq!(renamed_revision, revision);
        let stored = stored.unwrap();
        assert_eq!(stored.edit, edit);
        assert_eq!(stored.edited_at, timestamp);
        assert_eq!(fs::read(&renamed).unwrap(), original);
        save(dir.path(), &renamed, &revision, edit.clone()).unwrap();
        let bad = json!({"crop": {"x": 0, "y": 0, "width": 9, "height": 6}, "marks": []});
        assert!(save(dir.path(), &renamed, &revision, bad).is_err());
        assert_eq!(load(dir.path(), &renamed).unwrap().1.unwrap().edit, edit);
        let replacement = dir.path().join("replacement.png");
        let mut replacement_bytes = original.clone();
        *replacement_bytes.last_mut().unwrap() = 1;
        fs::write(&replacement, replacement_bytes).unwrap();
        fs::rename(&replacement, &renamed).unwrap();
        let (new_revision, saved) = load(dir.path(), &renamed).unwrap();
        assert_ne!(revision, new_revision);
        assert!(saved.is_none());
        assert!(save(dir.path(), &renamed, &revision, edit).is_err());
    }

    #[test]
    fn dimensions_follow_signature_not_extension() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.jpg");
        let mut bytes = Cursor::new(Vec::new());
        image::RgbaImage::new(8, 6)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        fs::write(&path, bytes.into_inner()).unwrap();
        let (revision, _) = load(dir.path(), &path).unwrap();
        let edit = json!({"crop": {"x": 0, "y": 0, "width": 8, "height": 6}, "marks": []});
        save(dir.path(), &path, &revision, edit.clone()).unwrap();
        assert_eq!(load(dir.path(), &path).unwrap().1.unwrap().edit, edit);
    }
}
