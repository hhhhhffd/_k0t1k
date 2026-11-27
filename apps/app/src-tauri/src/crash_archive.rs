//! Local, bounded snapshots of crashes observed by this launcher.
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use k0t1k_core::mclogs::mask_secrets;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::error::CommandResult;
use crate::state::{AppState, SessionId};

const MAX_LOG: usize = 8 * 1024 * 1024;
const MAX_REPORT: usize = 4 * 1024 * 1024;
// JSON may escape every input byte as six ASCII bytes.
const MAX_RECORD: u64 = 80 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveEntry {
    pub id: String,
    pub instance_id: String,
    pub instance_name: String,
    pub session_id: SessionId,
    pub started_at: DateTime<Utc>,
    pub exit_code: Option<i32>,
    pub has_crash_report: bool,
    pub log_truncated: bool,
    pub report_truncated: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedCrash {
    #[serde(flatten)]
    pub entry: ArchiveEntry,
    pub log: String,
    pub crash_report: Option<String>,
    pub report_unavailable_reason: Option<String>,
}

fn directory(root: &Path) -> io::Result<PathBuf> {
    let dir = root.join("crash-archive");
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700).create(&dir)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(&dir)?;
    let metadata = std::fs::symlink_metadata(&dir)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid crash archive directory"));
    }
    Ok(dir)
}

fn record_path(root: &Path, id: &str) -> io::Result<PathBuf> {
    if id.is_empty() || id.len() > 80 || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid crash archive id"));
    }
    Ok(directory(root)?.join(format!("{id}.json")))
}

pub fn load(root: &Path, id: &str) -> io::Result<ArchivedCrash> {
    let path = record_path(root, id)?;
    let metadata = std::fs::symlink_metadata(&path)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > MAX_RECORD {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid crash archive record"));
    }
    let record: ArchivedCrash = serde_json::from_reader(std::fs::File::open(path)?.take(MAX_RECORD + 1))?;
    if record.entry.id != id {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "crash archive id mismatch"));
    }
    Ok(record)
}

#[tauri::command]
pub fn get_crash_archive(state: State<'_, AppState>, id: String) -> CommandResult<ArchivedCrash> {
    Ok(load(state.paths.root(), &id)?)
}

#[tauri::command]
pub fn list_crash_archive(state: State<'_, AppState>) -> CommandResult<Vec<ArchiveEntry>> {
    let mut records = Vec::new();
    for entry in std::fs::read_dir(directory(state.paths.root())?)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".json")) else { continue };
        match load(state.paths.root(), id) {
            Ok(record) => records.push(record.entry),
            Err(error) => tracing::warn!("cannot read crash archive record: {error}"),
        }
    }
    records.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    Ok(records)
}

static NEXT_FILE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn create_file(dir: &Path, prefix: &str) -> io::Result<(String, std::fs::File)> {
    for _ in 0..100 {
        let sequence = NEXT_FILE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let name = format!("{prefix}-{}-{nanos}-{sequence}", std::process::id());
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
        match options.open(dir.join(&name)) {
            Ok(file) => return Ok((name, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "cannot reserve archive file"))
}

struct Spool { file: std::fs::File, path: PathBuf, bytes: usize, truncated: bool, error: Option<String>, reports: Vec<String> }
impl Drop for Spool { fn drop(&mut self) { if let Err(error) = std::fs::remove_file(&self.path) { tracing::warn!("cannot remove crash capture: {error}"); } } }
#[derive(Clone)]
pub struct Capture(Arc<Mutex<Spool>>);

impl Capture {
    pub fn new(root: &Path) -> io::Result<Self> {
        let dir = directory(root)?;
        let (name, file) = create_file(&dir, "capture")?;
        Ok(Self(Arc::new(Mutex::new(Spool { file, path: dir.join(name), bytes: 0, truncated: false, error: None, reports: Vec::new() }))))
    }

    pub fn line(&self, line: &str) {
        let mut spool = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(report) = report_hint(line) && !spool.reports.contains(&report) && spool.reports.len() < 16 {
            spool.reports.push(report);
        }
        if spool.error.is_some() { return; }
        let remaining = MAX_LOG.saturating_sub(spool.bytes);
        let mut end = line.len().min(remaining.saturating_sub(1));
        while !line.is_char_boundary(end) { end -= 1; }
        if end < line.len() || remaining == 0 { spool.truncated = true; }
        if remaining == 0 { return; }
        if let Err(error) = writeln!(spool.file, "{}", &line[..end]) {
            spool.error = Some(error.to_string());
        } else {
            spool.bytes += end + 1;
        }
    }

    pub fn save(&self, root: &Path, instance_id: &str, instance_name: &str, session_id: SessionId, started_at: DateTime<Utc>, exit_code: Option<i32>, game_dir: &Path, pid: Option<u32>, since: std::time::SystemTime, secrets: &[String]) -> io::Result<String> {
        let mut spool = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(error) = &spool.error { return Err(io::Error::other(error.clone())); }
        spool.file.flush()?;
        let mut log = String::new();
        std::fs::File::open(&spool.path)?.read_to_string(&mut log)?;
        let minecraft = minecraft_report(game_dir, &spool.reports, since);
        let report_path = match minecraft {
            Ok(Some(path)) => Some(path),
            Ok(None) => pid.map(|pid| game_dir.join(format!("hs_err_pid{pid}.log"))),
            Err(error) => { tracing::warn!("cannot identify Minecraft crash report: {error}"); None }
        };
        let (report, report_truncated) = match report_path {
            Some(path) => match read_report(&path, since, secrets) {
                Ok(report) => report,
                Err(error) => { tracing::warn!("cannot read session crash report: {error}"); (None, false) }
            },
            None => (None, false),
        };
        let dir = directory(root)?;
        let (id, mut temp) = create_file(&dir, "crash")?;
        let entry = ArchiveEntry { id: id.clone(), instance_id: instance_id.to_owned(), instance_name: instance_name.to_owned(), session_id, started_at, exit_code, has_crash_report: report.is_some(), log_truncated: spool.truncated, report_truncated };
        let record = ArchivedCrash { entry, log, report_unavailable_reason: if report.is_none() { Some("No crash report could be confidently associated with this session".into()) } else { None }, crash_report: report };
        let result = (|| {
            serde_json::to_writer(&mut temp, &record)?;
            temp.sync_all()?;
            std::fs::hard_link(dir.join(&id), record_path(root, &id)?)?;
            #[cfg(unix)]
            std::fs::File::open(&dir)?.sync_all()?;
            Ok::<_, io::Error>(())
        })();
        drop(temp);
        if let Err(error) = std::fs::remove_file(dir.join(&id)) { tracing::warn!("cannot remove temporary crash record: {error}"); }
        result?;
        Ok(id)
    }
}

fn report_hint(line: &str) -> Option<String> {
    let path = ["This crash report has been saved to:", "Crash report saved to:"]
        .iter().find_map(|marker| line.split_once(marker).map(|(_, path)| path))?.trim();
    let path = path.strip_prefix("#@!@#").unwrap_or(path).trim().trim_matches('"');
    if path.is_empty() || path.len() > 4096 { None } else { Some(path.to_owned()) }
}

fn minecraft_report(game_dir: &Path, hints: &[String], since: std::time::SystemTime) -> io::Result<Option<PathBuf>> {
    if hints.is_empty() { return Ok(None); }
    let reports = game_dir.join("crash-reports");
    let metadata = match std::fs::symlink_metadata(&reports) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() { return Ok(None); }
    let reports = reports.canonicalize()?;
    let mut found = None;
    for hint in hints {
        let path = Path::new(hint);
        let path = if path.is_absolute() { path.to_owned() } else { game_dir.join(path) };
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
        if !name.starts_with("crash-") || !name.ends_with(".txt") { continue; }
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.modified()? < since { continue; }
        let path = path.canonicalize()?;
        if path.parent() != Some(reports.as_path()) { continue; }
        if found.as_ref().is_some_and(|old| old != &path) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "multiple session crash reports"));
        }
        found = Some(path);
    }
    Ok(found)
}

fn read_report(path: &Path, since: std::time::SystemTime, secrets: &[String]) -> io::Result<(Option<String>, bool)> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((None, false)),
        Err(e) => return Err(e),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.modified()? < since { return Ok((None, false)); }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MAX_REPORT as u64 + 1).read_to_end(&mut bytes)?;
    let truncated = bytes.len() > MAX_REPORT;
    bytes.truncate(MAX_REPORT);
    Ok((Some(mask_secrets(&String::from_utf8_lossy(&bytes), secrets)), truncated))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn archives_are_unique_and_survive_capture_drop() {
        let dir = tempfile::tempdir().unwrap();
        let first = Capture::new(dir.path()).unwrap();
        let second = Capture::new(dir.path()).unwrap();
        first.line("first session");
        second.line("second session");
        let now = Utc::now();
        let since = SystemTime::now();
        let a = first.save(dir.path(), "i", "instance", 1, now, Some(1), dir.path(), None, since, &[]).unwrap();
        let b = second.save(dir.path(), "i", "instance", 1, now, Some(2), dir.path(), None, since, &[]).unwrap();
        drop((first, second));
        assert_ne!(a, b);
        assert_eq!(load(dir.path(), &a).unwrap().log, "first session\n");
        assert_eq!(load(dir.path(), &b).unwrap().log, "second session\n");
        assert!(load(dir.path(), "../outside").is_err());
    }

    #[test]
    fn minecraft_report_is_taken_only_from_session_hint_inside_game_directory() {
        let dir = tempfile::tempdir().unwrap();
        let reports = dir.path().join("crash-reports");
        std::fs::create_dir(&reports).unwrap();
        let since = SystemTime::now() - Duration::from_secs(5);
        let path = reports.join("crash-2026-client.txt");
        std::fs::write(&path, "Minecraft crash report").unwrap();
        let capture = Capture::new(dir.path()).unwrap();
        capture.line(&format!("#@!@# Game crashed! Crash report saved to: #@!@# {}", path.display()));
        let id = capture.save(dir.path(), "i", "n", 1, Utc::now(), Some(1), dir.path(), None, since, &[]).unwrap();
        assert_eq!(load(dir.path(), &id).unwrap().crash_report.as_deref(), Some("Minecraft crash report"));
        let outside = dir.path().join("crash-outside.txt");
        std::fs::write(&outside, "other").unwrap();
        assert!(minecraft_report(dir.path(), &[outside.display().to_string()], since).unwrap().is_none());
    }

    #[test]
    fn report_is_pid_bound_fresh_and_redacted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hs_err_pid42.log");
        std::fs::write(&path, "password fixture-secret").unwrap();
        let since = SystemTime::now() - Duration::from_secs(5);
        let (report, _) = read_report(&path, since, &["fixture-secret".into()]).unwrap();
        assert!(!report.unwrap().contains("fixture-secret"));
        assert!(read_report(&path, SystemTime::now() + Duration::from_secs(5), &[]).unwrap().0.is_none());
    }

    #[test]
    fn log_limit_is_bounded_and_flagged() {
        let dir = tempfile::tempdir().unwrap();
        let capture = Capture::new(dir.path()).unwrap();
        capture.line(&"a".repeat(MAX_LOG + 1));
        let id = capture.save(dir.path(), "i", "n", 1, Utc::now(), Some(1), dir.path(), None, SystemTime::now(), &[]).unwrap();
        let record = load(dir.path(), &id).unwrap();
        assert!(record.entry.log_truncated);
        assert!(record.log.len() <= MAX_LOG);
    }
}
