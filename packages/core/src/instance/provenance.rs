//! Entries positively attributed to an instance, stored beside its instance.json.
//! A name alone is not proof: another instance may have replaced the shared file.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use super::{Instance, InstanceManager, SharedFolder};
use crate::error::{Error, IoContext, Result};
use crate::paths::Paths;
use crate::settings::write_json_atomic;

type Entries = BTreeMap<String, String>;
type Ledger = BTreeMap<SharedFolder, Entries>;
static LEDGER: Mutex<()> = Mutex::new(());

fn ledger_path(game: &Path) -> Result<PathBuf> {
    game.parent()
        .map(|dir| dir.join("shared-ownership.json"))
        .ok_or_else(|| Error::Other("instance game directory has no parent".into()))
}

fn load(path: &Path) -> Result<Ledger> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Ledger::new()),
        Err(error) => Err(error).at(path),
    }
}

pub(super) fn owned(game: &Path, folder: SharedFolder) -> Result<Entries> {
    Ok(load(&ledger_path(game)?)?
        .remove(&folder)
        .unwrap_or_default())
}

pub(super) fn record(game: &Path, folder: SharedFolder, entries: Entries) -> Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let _lock = LEDGER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = ledger_path(game)?;
    let mut ledger = load(&path)?;
    ledger.entry(folder).or_default().extend(entries);
    write_json_atomic(&path, &ledger)
}

fn plain(name: &str) -> bool {
    !name.contains(['/', '\\', ':'])
        && matches!(Path::new(name).components().next(), Some(Component::Normal(part)) if part == name)
}

fn kind(path: &Path) -> Result<Option<bool>> {
    let ty = match std::fs::symlink_metadata(path) {
        Ok(ty) => ty,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).at(path),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if ty.file_attributes() & 0x400 != 0 {
            return Ok(None); // reparse point, including directory junctions
        }
    }
    Ok(if ty.is_dir() {
        Some(true)
    } else if ty.is_file() {
        Some(false)
    } else {
        None
    })
}

/// Hash a regular file or directory tree, rejecting links and special files. When `target` is
/// supplied, copy exactly the bytes hashed into a private staging directory.
fn hash_tree(source: &Path, target: Option<&Path>, depth: u8) -> Result<Option<[u8; 32]>> {
    if depth >= 64 {
        return Err(Error::Other(format!(
            "resource folder is too deeply nested: {}",
            source.display()
        )));
    }
    let Some(directory) = kind(source)? else {
        return Ok(None);
    };
    let mut hash = Sha256::new();
    if directory {
        hash.update([1]);
        if let Some(target) = target {
            std::fs::create_dir(target).at(target)?;
        }
        let mut children = std::fs::read_dir(source)
            .at(source)?
            .collect::<std::io::Result<Vec<_>>>()
            .at(source)?;
        children.sort_by_key(|child| child.file_name());
        for child in children {
            let name = child.file_name();
            let name_bytes = name.as_encoded_bytes();
            let target = target.map(|target| target.join(&name));
            let Some(digest) = hash_tree(&child.path(), target.as_deref(), depth + 1)? else {
                return Ok(None);
            };
            hash.update((name_bytes.len() as u64).to_le_bytes());
            hash.update(name_bytes);
            hash.update(digest);
        }
    } else {
        hash.update([0]);
        let mut input = std::io::BufReader::new(std::fs::File::open(source).at(source)?);
        let mut output = target
            .map(|path| {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .at(path)
            })
            .transpose()?;
        let mut buffer = [0; 32 * 1024];
        loop {
            use std::io::{Read, Write};
            let size = input.read(&mut buffer).at(source)?;
            if size == 0 {
                break;
            }
            hash.update(&buffer[..size]);
            if let (Some(output), Some(target)) = (&mut output, target) {
                output.write_all(&buffer[..size]).at(target)?;
            }
        }
    }
    Ok(Some(hash.finalize().into()))
}

pub(super) fn fingerprint(path: &Path) -> Result<Option<String>> {
    Ok(hash_tree(path, None, 0)?.map(hex::encode))
}

fn shared_for(paths: &Paths, instance: &Instance, folder: SharedFolder) -> Result<Option<PathBuf>> {
    if !folder.is_linked() || !instance.shared_folders.contains(&folder) {
        return Ok(None);
    }
    let shared = paths.shared_dir().join(folder.dir_name());
    let link = instance.game_dir(paths).join(folder.dir_name());
    if !super::fsutil::is_link(&link)
        || std::fs::canonicalize(&link).at(&link)? != std::fs::canonicalize(&shared).at(&shared)?
    {
        return Ok(None);
    }
    Ok(Some(shared))
}

/// The original owner of the exact shared file, snapshotted before changing it. The instance
/// initiating the change need not be the owner.
pub struct SharedFileOwner {
    game: PathBuf,
    shared: PathBuf,
    folder: SharedFolder,
    name: String,
}

pub fn file_owner(
    manager: &InstanceManager,
    instance: &Instance,
    folder: SharedFolder,
    name: &str,
) -> Result<Option<SharedFileOwner>> {
    if !plain(name) {
        return Ok(None);
    }
    let Some(shared) = shared_for(manager.paths(), instance, folder)? else {
        return Ok(None);
    };
    let Some(digest) = fingerprint(&shared.join(name))? else {
        return Ok(None);
    };
    let mut owner = None;
    for candidate in manager.list()?.instances {
        let game = candidate.game_dir(manager.paths());
        if owned(&game, folder)?.get(name) == Some(&digest) {
            if owner.is_some() {
                return Ok(None);
            }
            owner = Some(SharedFileOwner {
                game,
                shared: shared.clone(),
                folder,
                name: name.to_owned(),
            });
        }
    }
    Ok(owner)
}

impl SharedFileOwner {
    /// Update the original owner's ledger after a successful edit, or remove the entry on deletion.
    pub fn after_edit(self, new_name: Option<&str>) -> Result<()> {
        let new_entry = match new_name.filter(|name| plain(name)) {
            Some(name) => {
                fingerprint(&self.shared.join(name))?.map(|digest| (name.to_owned(), digest))
            }
            None => None,
        };
        let _lock = LEDGER
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let path = ledger_path(&self.game)?;
        let mut ledger = load(&path)?;
        let entries = ledger.entry(self.folder).or_default();
        entries.remove(&self.name);
        entries.extend(new_entry);
        write_json_atomic(&path, &ledger)
    }
}

/// Record only genuinely new files created through a known instance, never an overwrite or a
/// file found by scanning a shared directory.
pub fn record_shared_files<'a>(
    paths: &Paths,
    instance: &Instance,
    folder: SharedFolder,
    files: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    let Some(shared) = shared_for(paths, instance, folder)? else {
        return Ok(());
    };
    let game = instance.game_dir(paths);
    let mut entries = Entries::new();
    for name in files {
        if plain(name)
            && let Some(digest) = fingerprint(&shared.join(name))?
        {
            entries.insert(name.to_owned(), digest);
        }
    }
    record(&game, folder, entries)
}

/// Restore only entries whose current content is still what this instance added. On any error the
/// caller discards staging and keeps the shared folder linked.
pub(super) fn copy_owned(
    game: &Path,
    folder: SharedFolder,
    shared: &Path,
    staged: &Path,
) -> Result<()> {
    for (name, digest) in owned(game, folder)? {
        if !plain(&name) {
            continue;
        }
        let source = shared.join(&name);
        if fingerprint(&source)?.as_deref() != Some(&digest) {
            continue;
        }
        let target = staged.join(&name);
        if hash_tree(&source, Some(&target), 0)?
            .map(hex::encode)
            .as_deref()
            != Some(&digest)
        {
            return Err(Error::Other(format!(
                "shared file changed while it was being copied: {name}"
            )));
        }
    }
    Ok(())
}
