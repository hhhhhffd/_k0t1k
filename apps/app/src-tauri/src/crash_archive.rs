//! Local, bounded snapshots of crashes observed by this launcher.
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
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
const MAX_HEADER: usize = 256 * 1024;
const HEADER_MAGIC: &[u8] = b"K0T1K-CRASH-1 ";
const TRUNCATION_MARKER: &str = "\n[earlier log truncated]\n";
// Reserve room for the marker and replacement characters at UTF-8 ring boundaries.
const CAPTURE_LIMIT: usize = MAX_LOG - 64;
const PREFIX_LIMIT: usize = CAPTURE_LIMIT / 4;
const TAIL_LIMIT: usize = CAPTURE_LIMIT - PREFIX_LIMIT;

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
    let dir = directory(root)?;
    let legacy = dir.join(format!("{id}.json"));
    match std::fs::symlink_metadata(&legacy) {
        Ok(_) => return Ok(legacy),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {},
        Err(error) => return Err(error),
    }
    let entry_dir = dir.join(id);
    let metadata = std::fs::symlink_metadata(&entry_dir)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid crash archive entry directory"));
    }
    Ok(entry_dir.join("record.json"))
}

fn open_record(root: &Path, id: &str) -> io::Result<std::fs::File> {
    let path = record_path(root, id)?;
    let metadata = std::fs::symlink_metadata(&path)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > MAX_RECORD {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid crash archive record"));
    }
    std::fs::File::open(path)
}

// Old records were a single JSON object whose metadata precedes the log. Read just that
// prefix too, so existing records remain visible without reading or rewriting their bodies.
fn read_header(reader: &mut impl Read, id: &str) -> io::Result<(ArchiveEntry, bool)> {
    let mut bytes = vec![0; HEADER_MAGIC.len()];
    reader.read_exact(&mut bytes)?;
    if bytes == HEADER_MAGIC {
        let mut size = [0; 4];
        reader.read_exact(&mut size)?;
        let size = u32::from_be_bytes(size) as usize;
        if size > MAX_HEADER { return Err(io::Error::new(io::ErrorKind::InvalidData, "crash archive header too large")); }
        let mut header = vec![0; size];
        reader.read_exact(&mut header)?;
        let entry: ArchiveEntry = serde_json::from_slice(&header)?;
        if entry.id != id { return Err(io::Error::new(io::ErrorKind::InvalidData, "crash archive id mismatch")); }
        return Ok((entry, true));
    }
    let mut byte = [0];
    while bytes.len() < MAX_HEADER {
        reader.read_exact(&mut byte)?;
        bytes.push(byte[0]);
        if bytes.ends_with(b",\"log\":") {
            bytes.truncate(bytes.len() - b",\"log\":".len());
            bytes.push(b'}');
            let entry: ArchiveEntry = serde_json::from_slice(&bytes)?;
            if entry.id != id { return Err(io::Error::new(io::ErrorKind::InvalidData, "crash archive id mismatch")); }
            return Ok((entry, false));
        }
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, "crash archive header too large"))
}

pub fn load(root: &Path, id: &str) -> io::Result<ArchivedCrash> {
    let mut reader = open_record(root, id)?;
    let (entry, header_format) = read_header(&mut reader, id)?;
    if !header_format { reader.seek(SeekFrom::Start(0))?; }
    let record: ArchivedCrash = serde_json::from_reader(BufReader::new(reader.take(MAX_RECORD + 1)))?;
    if record.entry.id != entry.id {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "crash archive id mismatch"));
    }
    Ok(record)
}

#[tauri::command]
pub async fn get_crash_archive(state: State<'_, AppState>, id: String) -> CommandResult<ArchivedCrash> {
    let root = state.paths.root().to_owned();
    Ok(tokio::task::spawn_blocking(move || load(&root, &id)).await??)
}

fn list(root: &Path) -> io::Result<Vec<ArchiveEntry>> {
    let mut records = Vec::new();
    for entry in std::fs::read_dir(directory(root)?)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let id = if let Some(id) = name.strip_suffix(".json") {
            id
        } else {
            let metadata = entry.file_type()?;
            if !metadata.is_dir() || metadata.is_symlink() { continue; }
            name
        };
        let result = open_record(root, id).and_then(|mut reader| read_header(&mut reader, id));
        match result {
            Ok((entry, _)) => records.push(entry),
            Err(error) => tracing::warn!("cannot read crash archive record: {error}"),
        }
    }
    records.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    Ok(records)
}

#[tauri::command]
pub async fn list_crash_archive(state: State<'_, AppState>) -> CommandResult<Vec<ArchiveEntry>> {
    let root = state.paths.root().to_owned();
    Ok(tokio::task::spawn_blocking(move || list(&root)).await??)
}

static NEXT_FILE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn unique_name(prefix: &str) -> String {
    let sequence = NEXT_FILE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    format!("{prefix}-{}-{nanos}-{sequence}", std::process::id())
}

fn create_file(dir: &Path, prefix: &str) -> io::Result<(String, std::fs::File)> {
    for _ in 0..100 {
        let name = unique_name(prefix);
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

fn reserve_entry(dir: &Path) -> io::Result<(String, PathBuf)> {
    for _ in 0..100 {
        let id = unique_name("crash");
        match std::fs::symlink_metadata(dir.join(format!("{id}.json"))) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {},
            Err(error) => return Err(error),
        }
        let path = dir.join(&id);
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok((id, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "cannot reserve archive directory"))
}

struct Spool {
    file: std::fs::File,
    path: PathBuf,
    prefix_len: usize,
    tail_len: usize,
    tail_next: usize,
    truncated: bool,
    error: Option<String>,
    reports: Vec<String>,
}

impl Spool {
    fn write_bytes(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        if self.prefix_len < PREFIX_LIMIT {
            let count = bytes.len().min(PREFIX_LIMIT - self.prefix_len);
            self.file.seek(SeekFrom::Start(self.prefix_len as u64))?;
            self.file.write_all(&bytes[..count])?;
            self.prefix_len += count;
            bytes = &bytes[count..];
        }
        if bytes.len() > TAIL_LIMIT {
            self.truncated = true;
            bytes = &bytes[bytes.len() - TAIL_LIMIT..];
        }
        while !bytes.is_empty() {
            let count = bytes.len().min(TAIL_LIMIT - self.tail_next);
            self.file.seek(SeekFrom::Start((PREFIX_LIMIT + self.tail_next) as u64))?;
            self.file.write_all(&bytes[..count])?;
            if count > TAIL_LIMIT - self.tail_len { self.truncated = true; }
            self.tail_len = (self.tail_len + count).min(TAIL_LIMIT);
            self.tail_next = (self.tail_next + count) % TAIL_LIMIT;
            bytes = &bytes[count..];
        }
        Ok(())
    }

    fn snapshot(&mut self) -> io::Result<String> {
        self.file.flush()?;
        let mut prefix = vec![0; self.prefix_len];
        self.file.seek(SeekFrom::Start(0))?;
        self.file.read_exact(&mut prefix)?;
        let mut tail = vec![0; self.tail_len];
        if self.tail_len > 0 {
            self.file.seek(SeekFrom::Start(PREFIX_LIMIT as u64))?;
            self.file.read_exact(&mut tail)?;
            if self.truncated { tail.rotate_left(self.tail_next); }
        }
        if !self.truncated {
            prefix.extend_from_slice(&tail);
            return Ok(String::from_utf8_lossy(&prefix).into_owned());
        }
        Ok(format!("{}{TRUNCATION_MARKER}{}", String::from_utf8_lossy(&prefix), String::from_utf8_lossy(&tail)))
    }
}

impl Drop for Spool { fn drop(&mut self) { if let Err(error) = std::fs::remove_file(&self.path) { tracing::warn!("cannot remove crash capture: {error}"); } } }
#[derive(Clone)]
pub struct Capture(Arc<Mutex<Spool>>);

impl Capture {
    pub fn new(root: &Path) -> io::Result<Self> {
        let dir = directory(root)?;
        let (name, file) = create_file(&dir, "capture")?;
        Ok(Self(Arc::new(Mutex::new(Spool { file, path: dir.join(name), prefix_len: 0, tail_len: 0, tail_next: 0, truncated: false, error: None, reports: Vec::new() }))))
    }

    pub fn line(&self, line: &str) {
        let mut spool = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(report) = report_hint(line) && !spool.reports.contains(&report) && spool.reports.len() < 16 {
            spool.reports.push(report);
        }
        if spool.error.is_some() { return; }
        if let Err(error) = spool.write_bytes(line.as_bytes()).and_then(|()| spool.write_bytes(b"\n")) {
            spool.error = Some(error.to_string());
        }
    }

    pub fn save(&self, root: &Path, instance_id: &str, instance_name: &str, session_id: SessionId, started_at: DateTime<Utc>, exit_code: Option<i32>, game_dir: &Path, pid: Option<u32>, since: std::time::SystemTime, secrets: &[String]) -> io::Result<String> {
        let mut spool = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(error) = &spool.error { return Err(io::Error::other(error.clone())); }
        let log = spool.snapshot()?;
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
        let (id, entry_dir) = reserve_entry(&dir)?;
        let entry = ArchiveEntry { id: id.clone(), instance_id: instance_id.to_owned(), instance_name: instance_name.to_owned(), session_id, started_at, exit_code, has_crash_report: report.is_some(), log_truncated: spool.truncated, report_truncated };
        let record = ArchivedCrash { entry, log, report_unavailable_reason: if report.is_none() { Some("No crash report could be confidently associated with this session".into()) } else { None }, crash_report: report };
        let pending = entry_dir.join(".pending");
        let result = (|| {
            let header = serde_json::to_vec(&record.entry)?;
            if header.len() > MAX_HEADER {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "crash archive header too large"));
            }
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
            let mut temp = options.open(&pending)?;
            temp.write_all(HEADER_MAGIC)?;
            temp.write_all(&(header.len() as u32).to_be_bytes())?;
            temp.write_all(&header)?;
            serde_json::to_writer(&mut temp, &record)?;
            temp.sync_all()?;
            drop(temp);
            std::fs::rename(&pending, entry_dir.join("record.json"))?;
            #[cfg(unix)]
            {
                std::fs::File::open(&entry_dir)?.sync_all()?;
                std::fs::File::open(&dir)?.sync_all()?;
            }
            Ok::<_, io::Error>(())
        })();
        if result.is_err() {
            if let Err(error) = std::fs::remove_file(&pending) && error.kind() != io::ErrorKind::NotFound {
                tracing::warn!("cannot remove temporary crash record: {error}");
            }
            if let Err(error) = std::fs::remove_dir(&entry_dir) && error.kind() != io::ErrorKind::DirectoryNotEmpty {
                tracing::warn!("cannot remove temporary crash directory: {error}");
            }
        }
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
    fn listing_reads_only_metadata_and_preserves_legacy_records() {
        let dir = tempfile::tempdir().unwrap();
        let capture = Capture::new(dir.path()).unwrap();
        capture.line("new log");
        let id = capture.save(dir.path(), "i", "n", 1, Utc::now(), Some(1), dir.path(), None, SystemTime::now(), &[]).unwrap();
        let current = load(dir.path(), &id).unwrap();
        let mut legacy = ArchivedCrash { entry: current.entry.clone(), log: "legacy body".into(), crash_report: None, report_unavailable_reason: None };
        legacy.entry.id = "legacy".into();
        let path = directory(dir.path()).unwrap().join("legacy.json");
        let bytes = serde_json::to_vec(&legacy).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let mut cursor = std::io::Cursor::new(&bytes);
        let (header, is_new) = read_header(&mut cursor, "legacy").unwrap();
        assert!(!is_new);
        assert_eq!(header.id, "legacy");
        assert!(cursor.position() < bytes.len() as u64);
        // The new format's body is deliberately invalid; listing must not parse it.
        let record = record_path(dir.path(), &id).unwrap();
        let encoded = std::fs::read(&record).unwrap();
        let size_offset = HEADER_MAGIC.len();
        let size = u32::from_be_bytes(encoded[size_offset..size_offset + 4].try_into().unwrap()) as usize;
        let mut cursor = std::io::Cursor::new(&encoded);
        assert!(read_header(&mut cursor, &id).unwrap().1);
        assert_eq!(cursor.position() as usize, size_offset + 4 + size);
        let mut file = std::fs::OpenOptions::new().append(true).open(&record).unwrap();
        file.write_all(b"invalid trailing body").unwrap();
        let entries = list(dir.path()).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(load(dir.path(), &id).is_err());
        assert_eq!(load(dir.path(), "legacy").unwrap().log, "legacy body");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn utf8_across_prefix_boundary_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let capture = Capture::new(dir.path()).unwrap();
        let input = format!("{}Жtail", "a".repeat(PREFIX_LIMIT - 1));
        capture.line(&input);
        let id = capture.save(dir.path(), "i", "n", 1, Utc::now(), Some(1), dir.path(), None, SystemTime::now(), &[]).unwrap();
        let record = load(dir.path(), &id).unwrap();
        assert!(!record.entry.log_truncated);
        assert_eq!(record.log, format!("{input}\n"));
    }

    #[test]
    fn log_limit_is_bounded_and_flagged() {
        let dir = tempfile::tempdir().unwrap();
        let capture = Capture::new(dir.path()).unwrap();
        capture.line("startup context");
        capture.line(&"a".repeat(MAX_LOG + 1));
        capture.line(&mask_secrets("last failure fixture-secret", &["fixture-secret"]));
        let id = capture.save(dir.path(), "i", "n", 1, Utc::now(), Some(1), dir.path(), None, SystemTime::now(), &[]).unwrap();
        let record = load(dir.path(), &id).unwrap();
        assert!(record.entry.log_truncated);
        assert!(record.log.len() <= MAX_LOG);
        assert!(record.log.starts_with("startup context\n"));
        assert!(record.log.contains(TRUNCATION_MARKER));
        assert!(record.log.ends_with("last failure ***\n"));
        assert!(!record.log.contains("fixture-secret"));
    }
}
