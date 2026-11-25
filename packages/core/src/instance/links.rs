//! Sharing folders (`resourcepacks`, `shaderpacks`, `screenshots`) between instances through one
//! folder per kind, `shared/<folder>`. The server list (`servers.dat`) is a file, so it is shared as a
//! synchronised copy instead (`servers::pull_shared`).
//!
//! The game dir entry becomes a symlink on unix and a directory junction on Windows. A junction
//! needs no administrator rights or Developer Mode, unlike a symlink, and works for a local directory.
//!
//! Future named pools (different shared sets for groups of instances) would add a pool id to the
//! shared path, `shared/<pool>/<folder>`, next to the `shared_dir().join(folder.dir_name())` below;
//! `SharedFolder` and the stored `sharedFolders` list (the implicit default pool) need no migration.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::fsutil::{create_dir_link, is_link, remove_link, unique_path};
use super::{provenance, servers};
use crate::error::{Error, IoContext, Result};
use crate::paths::Paths;

/// A game folder that can be shared between instances. Mods, config and saves are never shareable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SharedFolder {
    Resourcepacks,
    Shaderpacks,
    Screenshots,
    /// The server list, `servers.dat`. A file the game replaces on save, so it is synchronised
    /// instead of linked (see `servers::pull_shared`).
    Servers,
}

impl SharedFolder {
    pub const ALL: [SharedFolder; 4] = [Self::Resourcepacks, Self::Shaderpacks, Self::Screenshots, Self::Servers];

    /// Name of the entry in the game dir and under `shared/`.
    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Resourcepacks => "resourcepacks",
            Self::Shaderpacks => "shaderpacks",
            Self::Screenshots => "screenshots",
            Self::Servers => "servers.dat",
        }
    }

    /// Shared through a directory link; `false` for the synchronised file.
    pub(super) fn is_linked(self) -> bool {
        self != Self::Servers
    }
}

/// True when `path` already exists inside a linked shared folder of `game_dir`, i.e. it is a
/// file that a modpack must not replace.
pub fn exists_in_linked_shared_folder(game_dir: &Path, path: &Path) -> bool {
    path.exists()
        && SharedFolder::ALL.iter().filter(|folder| folder.is_linked()).any(|folder| {
            let link = game_dir.join(folder.dir_name());
            path.starts_with(&link) && is_link(&link)
        })
}

/// Make `<game_dir>/<folder>` point at the shared folder. Content already in a real folder is
/// moved into the shared one first (renamed on a name clash), so no user file is deleted.
/// Calling it again is harmless.
pub fn enable_shared(paths: &Paths, game_dir: &Path, folder: SharedFolder) -> Result<()> {
    if !folder.is_linked() {
        return servers::enable_shared_list(paths, game_dir);
    }
    let shared = paths.shared_dir().join(folder.dir_name());
    std::fs::create_dir_all(&shared).at(&shared)?;
    let link = game_dir.join(folder.dir_name());

    if is_link(&link) {
        remove_link(&link)?;
    } else if link.is_dir() {
        for entry in std::fs::read_dir(&link).at(&link)? {
            let entry = entry.at(&link)?;
            let name = entry.file_name();
            let target = unique_path(&shared, &name.to_string_lossy());
            let digest = provenance::fingerprint(&entry.path())?;
            std::fs::rename(entry.path(), &target).at(&target)?;
            if let (Some(name), Some(digest)) = (target.file_name().and_then(std::ffi::OsStr::to_str), digest)
                && let Err(error) = provenance::record(game_dir, folder, [(name.to_owned(), digest)].into())
            {
                if let Err(rollback) = std::fs::rename(&target, entry.path()) {
                    return Err(Error::Other(format!("{error}; could not restore {}: {rollback}", target.display())));
                }
                return Err(error);
            }
        }
        std::fs::remove_dir(&link).at(&link)?;
    } else if link.exists() {
        return Err(Error::Other(format!(
            "{} exists and is not a directory",
            link.display()
        )));
    }

    std::fs::create_dir_all(game_dir).at(game_dir)?;
    create_dir_link(&shared, &link)
}

/// Switch to a local copy of the files attributed to this instance. Unknown and other instances'
/// files stay in `shared/`; nothing in the shared folder is deleted.
pub fn disable_shared(paths: &Paths, game_dir: &Path, folder: SharedFolder) -> Result<()> {
    let link = game_dir.join(folder.dir_name());
    if !folder.is_linked() {
        return servers::disable_shared_list(paths, game_dir);
    }
    if !is_link(&link) {
        return Ok(());
    }
    let shared = paths.shared_dir().join(folder.dir_name());
    if std::fs::canonicalize(&link).at(&link)? != std::fs::canonicalize(&shared).at(&shared)? {
        return Err(Error::Other(format!("{} does not point at the shared folder", link.display())));
    }
    let staged = game_dir.join(format!(".shared-detach-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&staged).at(&staged)?;
    let result = (|| {
        provenance::copy_owned(game_dir, folder, &shared, &staged)?;
        remove_link(&link)?;
        if let Err(error) = std::fs::rename(&staged, &link).at(&link) {
            if let Err(rollback) = create_dir_link(&shared, &link) {
                return Err(Error::Other(format!("{error}; could not restore shared link: {rollback}")));
            }
            return Err(error);
        }
        Ok(())
    })();
    if result.is_err() && let Err(error) = std::fs::remove_dir_all(&staged) {
        tracing::warn!("could not remove shared-folder staging {}: {error}", staged.display());
    }
    result
}

/// Remove every shared-folder link of a game dir, leaving the shared content untouched. Used before
/// deleting an instance so a recursive delete can never reach shared files.
pub fn detach_all(game_dir: &Path) -> Result<()> {
    for folder in SharedFolder::ALL.into_iter().filter(|folder| folder.is_linked()) {
        let link = game_dir.join(folder.dir_name());
        if is_link(&link) {
            remove_link(&link)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    const PACKS: SharedFolder = SharedFolder::Resourcepacks;

    fn setup() -> (tempfile::TempDir, Paths, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().join("data"));
        let game = dir.path().join("data/instances/a/minecraft");
        std::fs::create_dir_all(&game).unwrap();
        (dir, paths, game)
    }

    #[test]
    fn enable_links_to_shared_folder() {
        let (_dir, paths, game) = setup();
        enable_shared(&paths, &game, PACKS).unwrap();
        enable_shared(&paths, &game, PACKS).unwrap();

        let link = game.join("resourcepacks");
        assert!(is_link(&link));
        std::fs::write(paths.shared_dir().join("resourcepacks/p.zip"), "pack").unwrap();
        assert_eq!(std::fs::read(link.join("p.zip")).unwrap(), b"pack");
    }

    #[test]
    fn deleting_a_shared_resource_does_not_delete_a_private_copy() {
        use crate::content::{ResourceKind, delete_resource, scan_resources};

        for (folder, kind) in [
            (SharedFolder::Resourcepacks, ResourceKind::ResourcePack),
            (SharedFolder::Shaderpacks, ResourceKind::ShaderPack),
        ] {
            let (_dir, paths, first) = setup();
            let second = paths.instances_dir().join("b/minecraft");
            let private = paths.instances_dir().join("c/minecraft");
            enable_shared(&paths, &first, folder).unwrap();
            enable_shared(&paths, &second, folder).unwrap();
            std::fs::create_dir_all(private.join(folder.dir_name())).unwrap();
            std::fs::write(first.join(folder.dir_name()).join("same.zip"), b"shared").unwrap();
            std::fs::write(private.join(folder.dir_name()).join("same.zip"), b"private").unwrap();
            std::fs::write(first.join("options.txt"), "resourcePacks:[first]").unwrap();
            std::fs::write(second.join("options.txt"), "resourcePacks:[second]").unwrap();

            assert_eq!(scan_resources(&first, kind).unwrap().len(), 1);
            assert_eq!(scan_resources(&second, kind).unwrap().len(), 1);
            delete_resource(&first, kind, "same.zip").unwrap();
            assert!(scan_resources(&first, kind).unwrap().is_empty());
            assert!(scan_resources(&second, kind).unwrap().is_empty());
            assert_eq!(std::fs::read(private.join(folder.dir_name()).join("same.zip")).unwrap(), b"private");
            assert_eq!(std::fs::read_to_string(first.join("options.txt")).unwrap(), "resourcePacks:[first]");
            assert_eq!(std::fs::read_to_string(second.join("options.txt")).unwrap(), "resourcePacks:[second]");
        }
    }

    #[test]
    fn existing_packs_are_moved_not_lost_or_overwritten() {
        let (_dir, paths, game) = setup();
        let shared = paths.shared_dir().join("resourcepacks");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(shared.join("same.zip"), "shared").unwrap();
        std::fs::create_dir_all(game.join("resourcepacks/folder-pack")).unwrap();
        std::fs::write(game.join("resourcepacks/same.zip"), "mine").unwrap();
        std::fs::write(game.join("resourcepacks/folder-pack/pack.mcmeta"), "{}").unwrap();

        enable_shared(&paths, &game, PACKS).unwrap();

        assert_eq!(std::fs::read(shared.join("same.zip")).unwrap(), b"shared");
        assert_eq!(std::fs::read(shared.join("same (1).zip")).unwrap(), b"mine");
        assert!(shared.join("folder-pack/pack.mcmeta").is_file());
    }

    #[test]
    fn disable_leaves_an_empty_folder_and_shared_intact() {
        let (_dir, paths, game) = setup();
        enable_shared(&paths, &game, PACKS).unwrap();
        std::fs::write(game.join("resourcepacks/p.zip"), "pack").unwrap();

        disable_shared(&paths, &game, PACKS).unwrap();
        let folder = game.join("resourcepacks");
        assert!(!is_link(&folder) && folder.is_dir());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        assert!(paths.shared_dir().join("resourcepacks/p.zip").is_file());

        // Not a link any more: a second disable is a no-op.
        std::fs::write(folder.join("own.zip"), "mine").unwrap();
        disable_shared(&paths, &game, PACKS).unwrap();
        assert!(folder.join("own.zip").is_file());
    }

    #[test]
    fn detach_keeps_confirmed_new_files_but_not_replaced_or_unknown_files() {
        let (_dir, paths, game) = setup();
        let mut instance = super::super::Instance::from_json(br#"{"name":"A","components":[],"created":"2026-01-01T00:00:00Z","sharedFolders":["resourcepacks"]}"#).unwrap();
        instance.id = "a".to_owned();
        enable_shared(&paths, &game, PACKS).unwrap();
        let folder = game.join("resourcepacks");
        for name in ["own.zip", "replaced.zip", "unknown.zip"] {
            std::fs::write(folder.join(name), "mine").unwrap();
        }
        provenance::record_shared_files(&paths, &instance, PACKS, ["own.zip", "replaced.zip"]).unwrap();
        std::fs::write(game.parent().unwrap().join(super::super::INSTANCE_FILE), serde_json::to_vec(&instance).unwrap()).unwrap();
        let manager = super::super::InstanceManager::new(paths.clone());
        let mut other = instance.clone();
        other.id = "b".to_owned();
        enable_shared(&paths, &other.game_dir(&paths), PACKS).unwrap();
        let owner = provenance::file_owner(&manager, &other, PACKS, "own.zip").unwrap().unwrap();
        std::fs::rename(folder.join("own.zip"), folder.join("own.zip.disabled")).unwrap();
        owner.after_edit(Some("own.zip.disabled")).unwrap();
        // Another instance adds the same bytes under the now-free original name.
        std::fs::write(folder.join("own.zip"), "mine").unwrap();
        provenance::record_shared_files(&paths, &other, PACKS, ["own.zip"]).unwrap();
        std::fs::write(folder.join("replaced.zip"), "another instance").unwrap();
        disable_shared(&paths, &game, PACKS).unwrap();
        assert_eq!(std::fs::read(folder.join("own.zip.disabled")).unwrap(), b"mine");
        assert!(!folder.join("own.zip").exists());
        assert!(!folder.join("replaced.zip").exists());
        assert!(!folder.join("unknown.zip").exists());
        assert_eq!(std::fs::read_dir(paths.shared_dir().join("resourcepacks")).unwrap().count(), 4);
    }

    #[test]
    fn disable_removes_the_synchronised_server_list() {
        let (_dir, paths, game) = setup();
        enable_shared(&paths, &game, SharedFolder::Servers).unwrap();
        std::fs::write(game.join("servers.dat"), "copy").unwrap();
        disable_shared(&paths, &game, SharedFolder::Servers).unwrap();
        assert!(!game.join("servers.dat").exists());
        disable_shared(&paths, &game, SharedFolder::Servers).unwrap();
    }

    #[test]
    fn regular_file_in_the_way_is_an_error() {
        let (_dir, paths, game) = setup();
        std::fs::write(game.join("resourcepacks"), "oops").unwrap();
        assert!(enable_shared(&paths, &game, PACKS).is_err());
    }

    #[test]
    fn each_folder_is_shared_independently_with_clash_renaming() {
        let (_dir, paths, game) = setup();
        for folder in [SharedFolder::Shaderpacks, SharedFolder::Screenshots] {
            let shared = paths.shared_dir().join(folder.dir_name());
            std::fs::create_dir_all(&shared).unwrap();
            std::fs::write(shared.join("a.png"), "shared").unwrap();
            std::fs::create_dir_all(game.join(folder.dir_name())).unwrap();
            std::fs::write(game.join(folder.dir_name()).join("a.png"), "mine").unwrap();

            enable_shared(&paths, &game, folder).unwrap();
            assert!(is_link(&game.join(folder.dir_name())));
            assert_eq!(std::fs::read(shared.join("a.png")).unwrap(), b"shared");
            assert_eq!(std::fs::read(shared.join("a (1).png")).unwrap(), b"mine");
        }
        assert!(!is_link(&game.join("resourcepacks")));

        disable_shared(&paths, &game, SharedFolder::Screenshots).unwrap();
        assert!(!is_link(&game.join("screenshots")));
        assert_eq!(std::fs::read(game.join("screenshots/a (1).png")).unwrap(), b"mine");
        assert!(!game.join("screenshots/a.png").exists());
        assert_eq!(std::fs::read(paths.shared_dir().join("screenshots/a.png")).unwrap(), b"shared");
        assert!(is_link(&game.join("shaderpacks")));
    }

    #[test]
    fn detach_all_removes_links_but_keeps_shared_content() {
        let (_dir, paths, game) = setup();
        for folder in SharedFolder::ALL.into_iter().filter(|folder| folder.is_linked()) {
            enable_shared(&paths, &game, folder).unwrap();
            std::fs::write(paths.shared_dir().join(folder.dir_name()).join("f"), "x").unwrap();
        }
        detach_all(&game).unwrap();
        for folder in SharedFolder::ALL.into_iter().filter(|folder| folder.is_linked()) {
            assert!(!game.join(folder.dir_name()).exists());
            assert!(paths.shared_dir().join(folder.dir_name()).join("f").is_file());
        }
    }

    #[test]
    fn only_existing_files_in_linked_folders_are_protected() {
        let (_dir, paths, game) = setup();
        enable_shared(&paths, &game, SharedFolder::Shaderpacks).unwrap();
        std::fs::write(game.join("shaderpacks/s.zip"), "x").unwrap();
        std::fs::create_dir_all(game.join("resourcepacks")).unwrap();
        std::fs::write(game.join("resourcepacks/r.zip"), "x").unwrap();

        assert!(exists_in_linked_shared_folder(&game, &game.join("shaderpacks/s.zip")));
        assert!(!exists_in_linked_shared_folder(&game, &game.join("shaderpacks/new.zip")));
        assert!(!exists_in_linked_shared_folder(&game, &game.join("resourcepacks/r.zip")));
    }
}
