use std::{
    collections::hash_map::DefaultHasher,
    fs::{self, OpenOptions},
    hash::{Hash, Hasher},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{EditDocument, MAX_REQUEST};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StoredEdit {
    path: String,
    fingerprint: u64,
    pub edit: Value,
    pub edited_at: u64,
}

fn identity(path: &Path) -> Result<(PathBuf, u64), String> {
    let path = fs::canonicalize(path).map_err(|e| e.to_string())?;
    let mut file = fs::File::open(&path).map_err(|e| e.to_string())?;
    let before = file.metadata().map_err(|e| e.to_string())?;
    let mut hash = DefaultHasher::new();
    before.len().hash(&mut hash);
    before
        .modified()
        .map_err(|e| e.to_string())?
        .hash(&mut hash);
    before.created().map_err(|e| e.to_string())?.hash(&mut hash);
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.write(&buffer[..n]);
    }
    let after = file.metadata().map_err(|e| e.to_string())?;
    if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
        return Err("Screenshot changed while reading".into());
    }
    Ok((path, hash.finish()))
}

fn storage_path(root: &Path, path: &Path) -> PathBuf {
    let mut hash = DefaultHasher::new();
    path.hash(&mut hash);
    root.join("screenshot-annotations")
        .join(format!("{:016x}.json", hash.finish()))
}

fn validate(edit: &Value, path: &Path) -> Result<(), String> {
    if serde_json::to_vec(edit).map_err(|e| e.to_string())?.len() > MAX_REQUEST {
        return Err("Edit too large".into());
    }
    let edit: EditDocument = serde_json::from_value(edit.clone()).map_err(|e| e.to_string())?;
    let (width, height) = image::image_dimensions(path).map_err(|e| e.to_string())?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 24_000_000 {
        return Err("Invalid screenshot dimensions".into());
    }
    edit.validate_dimensions(width, height)
}

pub(super) fn load(root: &Path, path: &Path) -> Result<Option<StoredEdit>, String> {
    let (path, fingerprint) = identity(path)?;
    let file = match fs::File::open(storage_path(root, &path)) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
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
    if stored.path != path.to_string_lossy() || stored.fingerprint != fingerprint {
        return Ok(None);
    }
    validate(&stored.edit, &path)?;
    Ok(Some(stored))
}

pub(super) fn save(root: &Path, path: &Path, edit: Value) -> Result<u64, String> {
    let (path, fingerprint) = identity(path)?;
    validate(&edit, &path)?;
    let edited_at = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis(),
    )
    .map_err(|e| e.to_string())?;
    let stored = StoredEdit {
        path: path.to_string_lossy().into_owned(),
        fingerprint,
        edit,
        edited_at,
    };
    let data = serde_json::to_vec(&stored).map_err(|e| e.to_string())?;
    let target = storage_path(root, &path);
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
        let original = fs::read(&image).unwrap();
        let edit = json!({"crop": {"x": 0, "y": 0, "width": 8, "height": 6}, "marks": []});
        assert!(load(dir.path(), &image).unwrap().is_none());
        let timestamp = save(dir.path(), &image, edit.clone()).unwrap();
        let stored = load(dir.path(), &image).unwrap().unwrap();
        assert_eq!(stored.edit, edit);
        assert_eq!(stored.edited_at, timestamp);
        assert_eq!(fs::read(&image).unwrap(), original);
        save(dir.path(), &image, edit.clone()).unwrap();
        let bad = json!({"crop": {"x": 0, "y": 0, "width": 9, "height": 6}, "marks": []});
        assert!(save(dir.path(), &image, bad).is_err());
        assert_eq!(load(dir.path(), &image).unwrap().unwrap().edit, edit);
        image::RgbaImage::new(7, 6).save(&image).unwrap();
        assert!(load(dir.path(), &image).unwrap().is_none());
    }
}
