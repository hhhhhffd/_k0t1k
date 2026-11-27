use std::path::{Path, PathBuf};

use crate::error::{IoContext, Result};

/// True for symlinks and, on Windows, directory junctions.
pub fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// Remove a link itself, never its target.
pub fn remove_link(path: &Path) -> Result<()> {
    // A directory symlink is removed with `remove_file` on unix but needs `remove_dir` on Windows.
    #[cfg(unix)]
    let removed = std::fs::remove_file(path);
    #[cfg(windows)]
    let removed = std::fs::remove_dir(path);
    removed.at(path)
}

/// Make `link` a directory link to `target`: a symlink on unix, a junction on Windows (no admin rights needed).
#[cfg(unix)]
pub fn create_dir_link(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link).at(link)
}

#[cfg(windows)]
pub fn create_dir_link(target: &Path, link: &Path) -> Result<()> {
    junction::create(target, link).at(link)
}

/// True when `path` is a link to somewhere inside `root`, i.e. another view of files `root` already holds.
pub fn is_link_inside(path: &Path, root: &Path) -> bool {
    is_link(path)
        && match (std::fs::canonicalize(path), std::fs::canonicalize(root)) {
            (Ok(target), Ok(root)) => target.starts_with(root),
            _ => false,
        }
}

/// Recursively copy `src` into `dst`, following links. `skip` gets each entry's path relative to `src`.
pub fn copy_dir(src: &Path, dst: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<()> {
    copy_dir_inner(src, dst, Path::new(""), skip, false)
}

/// Copy without following symlinks or Windows reparse points, including the source root.
pub fn copy_dir_without_links(src: &Path, dst: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<()> {
    if is_reparse(&std::fs::symlink_metadata(src).at(src)?) {
        return Err(crate::error::Error::Other(format!("instance game directory is a link: {}", src.display())));
    }
    copy_dir_inner(src, dst, Path::new(""), skip, true)
}

pub fn is_reparse_path(path: &Path) -> Result<bool> {
    Ok(is_reparse(&std::fs::symlink_metadata(path).at(path)?))
}

fn is_reparse(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    { metadata.file_type().is_symlink() }
}

fn copy_dir_inner(src: &Path, dst: &Path, relative: &Path, skip: &dyn Fn(&Path) -> bool, no_links: bool) -> Result<()> {
    std::fs::create_dir_all(dst).at(dst)?;
    for entry in std::fs::read_dir(src).at(src)? {
        let entry = entry.at(src)?;
        let entry_relative = relative.join(entry.file_name());
        if skip(&entry_relative) {
            continue;
        }
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let metadata = std::fs::symlink_metadata(&from).at(&from)?;
        if no_links && is_reparse(&metadata) { continue; }
        if std::fs::metadata(&from).at(&from)?.is_dir() {
            copy_dir_inner(&from, &to, &entry_relative, skip, no_links)?;
        } else {
            std::fs::copy(&from, &to).at(&from)?;
        }
    }
    Ok(())
}

/// `dir/name`, or `dir/name (n)` keeping the extension, whichever does not exist yet.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    (1..)
        .map(|n| dir.join(format!("{stem} ({n}){extension}")))
        .find(|candidate| !candidate.exists())
        .expect("an unbounded range always yields a free name")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_path_keeps_extension() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(unique_path(dir.path(), "a.zip"), dir.path().join("a.zip"));
        std::fs::write(dir.path().join("a.zip"), "").unwrap();
        assert_eq!(unique_path(dir.path(), "a.zip"), dir.path().join("a (1).zip"));
        std::fs::write(dir.path().join("a (1).zip"), "").unwrap();
        assert_eq!(unique_path(dir.path(), "a.zip"), dir.path().join("a (2).zip"));
    }

    #[test]
    fn copy_dir_applies_skip_to_relative_paths() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("keep/deep")).unwrap();
        std::fs::create_dir_all(src.join("skip")).unwrap();
        std::fs::write(src.join("keep/deep/f.txt"), "x").unwrap();
        std::fs::write(src.join("skip/f.txt"), "y").unwrap();

        let dst = dir.path().join("dst");
        copy_dir(&src, &dst, &|rel| rel == Path::new("skip")).unwrap();
        assert!(dst.join("keep/deep/f.txt").is_file());
        assert!(!dst.join("skip").exists());
    }
}
