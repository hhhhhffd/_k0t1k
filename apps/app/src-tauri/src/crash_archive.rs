//! Local, bounded snapshots of crashes observed by this launcher.
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use k0t1k_core::mclogs::mask_secrets;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::error::{AppError, CommandResult};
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
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_proven_log: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_origin: Option<ReportOrigin>,
    pub started_at: DateTime<Utc>,
    pub exit_code: Option<i32>,
    pub has_crash_report: bool,
    pub log_truncated: bool,
    pub report_truncated: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportOrigin {
    pub filename: String,
    pub size: u64,
    pub modified: u64,
    pub fingerprint: String,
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
    std::fs::create_dir_all(root)?;
    k0t1k_core::placement::create_owned_directory(&dir)?;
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

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    imported: usize,
    skipped: usize,
    errors: Vec<String>,
}

static IMPORT_LOCK: Mutex<()> = Mutex::new(());

fn real_directory(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_dir() && !meta.file_type().is_symlink()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn redact_imported(text: &str, limit: usize) -> (String, bool) {
    let text = k0t1k_core::mclogs::redact(text, &[]);
    if text.len() <= limit { return (text, false); }
    let marker = "\n[content truncated after redaction]\n";
    let mut end = (limit - marker.len()) / 4;
    while !text.is_char_boundary(end) { end -= 1; }
    let end = text[..end].rfind('\n').map_or(0, |at| at + 1);
    let mut start = text.len() - (limit - marker.len() - end);
    while !text.is_char_boundary(start) { start += 1; }
    if start > 0 && text.as_bytes()[start - 1] != b'\n' {
        start = text[start..].find('\n').map_or(text.len(), |at| start + at + 1);
    }
    (format!("{}{marker}{}", &text[..end], &text[start..]), true)
}

// Log files are examined once per instance, with bounded compressed and decoded input.
fn historical_logs(game_dir: &Path) -> io::Result<std::collections::HashMap<String, Option<(String, bool)>>> {
    let logs_dir = game_dir.join("logs");
    let mut matches = std::collections::HashMap::new();
    if !real_directory(&logs_dir)? { return Ok(matches); }
    let mut total = 0usize;
    let mut count = 0usize;
    for item in std::fs::read_dir(logs_dir)? {
        let item = item?;
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.ends_with(".log") && !name.ends_with(".log.gz") { continue; }
        let metadata = std::fs::symlink_metadata(item.path())?;
        if !metadata.is_file() || metadata.file_type().is_symlink() { continue; }
        count += 1;
        if count > 128 || metadata.len() > MAX_LOG as u64 { return Err(io::Error::other("log scan limit exceeded")); }
        total = total.saturating_add(metadata.len() as usize);
        if total > 32 * 1024 * 1024 { return Err(io::Error::other("log scan limit exceeded")); }
        let file = std::fs::File::open(item.path())?.take(MAX_LOG as u64 + 1);
        let reader: Box<dyn Read> = if name.ends_with(".gz") { Box::new(flate2::read::GzDecoder::new(file)) } else { Box::new(file) };
        let mut bytes = Vec::new();
        reader.take(MAX_LOG as u64 + 1).read_to_end(&mut bytes)?;
        total = total.saturating_add(bytes.len());
        if bytes.len() > MAX_LOG || total > 32 * 1024 * 1024 { return Err(io::Error::other("log scan limit exceeded")); }
        let after = std::fs::symlink_metadata(item.path())?;
        if !after.is_file() || after.file_type().is_symlink() || after.len() != metadata.len() || after.modified()? != metadata.modified()? {
            return Err(io::Error::other("log changed while scanning"));
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut names = std::collections::HashSet::new();
        for line in text.lines() {
            if let Some(hint) = report_hint(line) && let Some(report) = report_name(game_dir, &hint) && let Some(name) = report.to_str() {
                names.insert(name.to_owned());
            }
        }
        if names.len() != 1 { continue; }
        let Some(name) = names.into_iter().next() else { continue };
        let text = redact_imported(text.as_ref(), MAX_LOG);
        matches.entry(name).and_modify(|value| *value = None).or_insert(Some(text));
    }
    Ok(matches)
}

fn import_existing(state: &AppState) -> CommandResult<ImportResult> {
    let _guard = IMPORT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut result = ImportResult::default();
    let mut known = list(state.paths.root()).map_err(|_| AppError::new("Cannot read crash archive"))?;
    let instances = state.instances.list().map_err(|_| AppError::new("Cannot read instances"))?;
    if !instances.errors.is_empty() { result.errors.push("Some instances could not be read".into()); }
    for instance in instances.instances {
        let _instance_guard = match state.edit_stopped_instance(&instance.id) {
            Ok(guard) => guard,
            Err(_) => { result.errors.push("A running or busy instance was not scanned".into()); continue }
        };
        let base = instance.dir(&state.paths);
        let game = instance.game_dir(&state.paths);
        let reports = game.join("crash-reports");
        if !real_directory(&base)? || !real_directory(&game)? || !real_directory(&reports)? { continue; }
        let logs = match historical_logs(&game) {
            Ok(logs) => logs,
            Err(_) => { result.errors.push("Some logs could not be safely matched".into()); std::collections::HashMap::new() }
        };
        for item in std::fs::read_dir(&reports)? {
            let item = match item { Ok(item) => item, Err(_) => { result.errors.push("A report could not be read".into()); continue } };
            let name = item.file_name();
            let Some(name) = name.to_str() else { result.skipped += 1; continue };
            if !name.starts_with("crash-") || !name.ends_with(".txt") { continue; }
            let metadata = match std::fs::symlink_metadata(item.path()) {
                Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => metadata,
                Ok(_) => { result.skipped += 1; continue },
                Err(_) => { result.errors.push("A report could not be read".into()); continue },
            };
            if metadata.len() > MAX_REPORT as u64 { result.skipped += 1; result.errors.push("A report exceeded the size limit".into()); continue; }
            let modified = match metadata.modified() { Ok(time) => time, Err(_) => { result.errors.push("A report has no modification time".into()); continue } };
            let stamp = modified.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos().try_into().unwrap_or(u64::MAX);
            if known.iter().any(|entry| entry.instance_id == instance.id && entry.report_origin.as_ref().is_some_and(|origin| origin.filename == name && origin.size == metadata.len() && origin.modified == stamp)) {
                result.skipped += 1; continue;
            }
            let (report, _, origin) = match read_report(&item.path(), std::time::UNIX_EPOCH, &[]) {
                Ok((Some(report), false, Some(origin))) => (report, false, origin),
                _ => { result.errors.push("A report could not be safely read".into()); continue },
            };
            if known.iter().any(|entry| entry.instance_id == instance.id && entry.report_origin.as_ref().is_some_and(|old| old.fingerprint == origin.fingerprint)) {
                result.skipped += 1; continue;
            }
            let log = logs.get(name).and_then(|log| log.clone());
            let has_proven_log = log.is_some();
            let (log, log_truncated) = log.unwrap_or_default();
            let (report, report_truncated) = redact_imported(&report, MAX_REPORT);
            let entry = ArchiveEntry { id: String::new(), instance_id: instance.id.clone(), instance_name: instance.name.clone(), session_id: None, source: Some("imported".into()), has_proven_log: Some(has_proven_log), report_origin: Some(origin), started_at: DateTime::<Utc>::from(modified), exit_code: None, has_crash_report: true, log_truncated, report_truncated };
            let record = ArchivedCrash { entry: entry.clone(), log, crash_report: Some(report), report_unavailable_reason: None };
            match persist(state.paths.root(), record) {
                Ok(id) => { let mut entry = entry; entry.id = id; known.push(entry); result.imported += 1; },
                Err(_) => result.errors.push("A report could not be saved".into()),
            }
        }
    }
    Ok(result)
}

#[tauri::command]
pub async fn import_existing_crashes(state: State<'_, AppState>) -> CommandResult<ImportResult> {
    let app = (*state).clone();
    tokio::task::spawn_blocking(move || import_existing(&app)).await?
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
            if self.truncated {
                tail.rotate_left(self.tail_next);
                // The ring may start inside a sensitive line; do not retain a fragment whose
                // identifying prefix was overwritten before later privacy redaction.
                let first_line_end = tail.iter().position(|&byte| byte == b'\n').map_or(tail.len(), |at| at + 1);
                tail.drain(..first_line_end);
            }
        }
        if !self.truncated {
            prefix.extend_from_slice(&tail);
            return Ok(String::from_utf8_lossy(&prefix).into_owned());
        }
        // A cut prefix can also lose a sensitive marker that appeared later in that line.
        let prefix_end = prefix.iter().rposition(|&byte| byte == b'\n').map_or(0, |at| at + 1);
        prefix.truncate(prefix_end);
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

    pub fn save(&self, root: &Path, instance_id: &str, instance_name: &str, session_id: SessionId, started_at: DateTime<Utc>, exit_code: Option<i32>, game_dir: &Path, pid: Option<u32>, since: std::time::SystemTime, allow_minecraft_report: bool, secrets: &[String]) -> io::Result<String> {
        let mut spool = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(error) = &spool.error { return Err(io::Error::other(error.clone())); }
        let log = spool.snapshot()?;
        let minecraft = if allow_minecraft_report { minecraft_report(game_dir, &spool.reports, since) } else { Ok(None) };
        let report_path = match minecraft {
            Ok(Some(path)) => Some(path),
            Ok(None) => pid.map(|pid| game_dir.join(format!("hs_err_pid{pid}.log"))),
            Err(error) => { tracing::warn!("cannot identify Minecraft crash report: {error}"); None }
        };
        let (report, report_truncated, report_origin) = match report_path {
            Some(path) => match read_report(&path, since, secrets) {
                Ok(report) => report,
                Err(error) => { tracing::warn!("cannot read session crash report: {error}"); (None, false, None) }
            },
            None => (None, false, None),
        };
        let entry = ArchiveEntry { id: String::new(), instance_id: instance_id.to_owned(), instance_name: instance_name.to_owned(), session_id: Some(session_id), source: Some("live".into()), has_proven_log: Some(true), report_origin, started_at, exit_code, has_crash_report: report.is_some(), log_truncated: spool.truncated, report_truncated };
        let record = ArchivedCrash { entry, log, report_unavailable_reason: if report.is_none() { Some("No crash report could be confidently associated with this session".into()) } else { None }, crash_report: report };
        persist(root, record)
    }
}

fn persist(root: &Path, mut record: ArchivedCrash) -> io::Result<String> {
        let dir = directory(root)?;
        let (id, entry_dir) = reserve_entry(&dir)?;
        record.entry.id = id.clone();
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

fn report_hint(line: &str) -> Option<String> {
    let path = ["This crash report has been saved to:", "Crash report saved to:"]
        .iter().find_map(|marker| line.split_once(marker).map(|(_, path)| path))?.trim();
    let path = path.strip_prefix("#@!@#").unwrap_or(path).trim().trim_matches('"');
    if path.is_empty() || path.len() > 4096 { None } else { Some(path.to_owned()) }
}

fn report_name<'a>(game_dir: &Path, hint: &'a str) -> Option<&'a std::ffi::OsStr> {
    use std::path::Component;
    if hint.starts_with("//") || hint.starts_with("\\\\") { return None; }
    let path = Path::new(hint);
    let relative = if path.is_absolute() { path.strip_prefix(game_dir).ok()? } else { path };
    let mut parts = relative.components().filter(|part| *part != Component::CurDir);
    if parts.next()? != Component::Normal(std::ffi::OsStr::new("crash-reports")) { return None; }
    let Component::Normal(name) = parts.next()? else { return None };
    if parts.next().is_some() { return None; }
    let name_text = name.to_str()?;
    if !name_text.starts_with("crash-") || !name_text.ends_with(".txt") { return None; }
    Some(name)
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
        let Some(name) = report_name(game_dir, hint) else { continue };
        let path = game_dir.join("crash-reports").join(name);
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

fn read_report(path: &Path, since: std::time::SystemTime, secrets: &[String]) -> io::Result<(Option<String>, bool, Option<ReportOrigin>)> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((None, false, None)),
        Err(e) => return Err(e),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.modified()? < since { return Ok((None, false, None)); }
    let modified = metadata.modified()?;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MAX_REPORT as u64 + 1).read_to_end(&mut bytes)?;
    let after = std::fs::symlink_metadata(path)?;
    if !after.is_file() || after.file_type().is_symlink() || after.len() != metadata.len() || after.modified()? != modified {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "report changed while reading"));
    }
    let truncated = bytes.len() > MAX_REPORT;
    bytes.truncate(MAX_REPORT);
    let origin = if !truncated {
        let filename = path.file_name().and_then(|name| name.to_str()).ok_or_else(|| io::Error::other("invalid report filename"))?.to_owned();
        let modified = modified.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos().try_into().unwrap_or(u64::MAX);
        Some(ReportOrigin { filename, size: metadata.len(), modified, fingerprint: k0t1k_core::scancache::sha1_bytes(&bytes) })
    } else { None };
    Ok((Some(mask_secrets(&String::from_utf8_lossy(&bytes), secrets)), truncated, origin))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn test_state(root: &Path) -> AppState {
        use crate::datadir::{DataDirSource, DataLocation};
        AppState::new(DataLocation { root: root.to_owned(), exe_dir: root.to_owned(), source: DataDirSource::Custom }).unwrap()
    }

    fn create_instance(state: &AppState, name: &str) -> k0t1k_core::instance::Instance {
        state.instances.create(k0t1k_core::instance::NewInstance {
            name: name.into(), icon: None, group: None,
            components: vec![k0t1k_core::component::ComponentSpec { uid: "net.minecraft".into(), version: "1.21.1".into(), dependency_only: false, disabled: false }],
            managed_pack: None,
        }).unwrap()
    }

    #[test]
    fn import_matches_gzip_logs_without_crossing_instances_and_deduplicates() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let first = create_instance(&state, "first");
        let second = create_instance(&state, "second");
        for instance in [&first, &second] {
            let game = instance.game_dir(&state.paths);
            std::fs::create_dir_all(game.join("crash-reports")).unwrap();
            std::fs::create_dir_all(game.join("logs")).unwrap();
            std::fs::write(game.join("crash-reports/crash-test.txt"), "same report").unwrap();
        }
        let first_game = first.game_dir(&state.paths);
        let report = first_game.join("crash-reports/crash-test.txt");
        let file = std::fs::File::create(first_game.join("logs/old.log.gz")).unwrap();
        let mut gzip = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        write!(gzip, "first line\n{}", "ordinary line\n".repeat(26_000)).unwrap();
        writeln!(gzip, "Crash report saved to: {}", report.display()).unwrap();
        gzip.finish().unwrap();
        std::fs::write(second.game_dir(&state.paths).join("logs/latest.log"), format!("Crash report saved to: {}", report.display())).unwrap();
        let result = import_existing(&state).unwrap();
        assert_eq!(result.imported, 2);
        assert!(result.errors.is_empty());
        let entries = list(dir.path()).unwrap();
        let first_entry = entries.iter().find(|entry| entry.instance_id == first.id).unwrap();
        let second_entry = entries.iter().find(|entry| entry.instance_id == second.id).unwrap();
        assert_eq!(first_entry.has_proven_log, Some(true));
        assert_eq!(second_entry.has_proven_log, Some(false));
        assert!(first_entry.session_id.is_none() && second_entry.session_id.is_none());
        let first_log = load(dir.path(), &first_entry.id).unwrap().log;
        assert!(first_log.starts_with("first line\n"));
        assert!(first_log.contains("Crash report saved"));
        assert!(first_log.lines().count() > 25_000);
        assert!(!first_entry.log_truncated);
        std::fs::write(first_game.join("logs/latest.log"), format!("Crash report saved to: {}", report.display())).unwrap();
        assert!(historical_logs(&first_game).unwrap().get("crash-test.txt").unwrap().is_none());
        let again = import_existing(&state).unwrap();
        assert_eq!((again.imported, again.skipped), (0, 2));
        assert!(again.errors.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn import_rejects_linked_reports_and_logs() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let instance = create_instance(&state, "linked");
        let game = instance.game_dir(&state.paths);
        std::fs::create_dir_all(game.join("crash-reports")).unwrap();
        std::fs::create_dir_all(game.join("logs")).unwrap();
        let foreign = dir.path().join("foreign.txt");
        std::fs::write(&foreign, "foreign data").unwrap();
        std::os::unix::fs::symlink(&foreign, game.join("crash-reports/crash-link.txt")).unwrap();
        std::os::unix::fs::symlink(&foreign, game.join("logs/latest.log")).unwrap();
        let result = import_existing(&state).unwrap();
        assert_eq!((result.imported, result.skipped), (0, 1));
        assert!(list(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn import_skips_a_report_already_archived_from_live_session() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let instance = create_instance(&state, "first");
        let game = instance.game_dir(&state.paths);
        std::fs::create_dir_all(game.join("crash-reports")).unwrap();
        let report = game.join("crash-reports/crash-test.txt");
        std::fs::write(&report, "same report").unwrap();
        let capture = Capture::new(dir.path()).unwrap();
        capture.line(&format!("Crash report saved to: {}", report.display()));
        let id = capture.save(dir.path(), &instance.id, &instance.name, 7, Utc::now(), Some(1), &game, None, SystemTime::now() - Duration::from_secs(5), true, &[]).unwrap();
        assert!(load(dir.path(), &id).unwrap().entry.report_origin.is_some());
        std::fs::write(game.join("crash-reports/crash-copy.txt"), "same report").unwrap();
        let result = import_existing(&state).unwrap();
        assert_eq!((result.imported, result.skipped), (0, 2));
    }

    #[test]
    fn archives_are_unique_and_survive_capture_drop() {
        let dir = tempfile::tempdir().unwrap();
        let first = Capture::new(dir.path()).unwrap();
        let second = Capture::new(dir.path()).unwrap();
        first.line("first session");
        second.line("second session");
        let now = Utc::now();
        let since = SystemTime::now();
        let a = first.save(dir.path(), "i", "instance", 1, now, Some(1), dir.path(), None, since, true, &[]).unwrap();
        let b = second.save(dir.path(), "i", "instance", 1, now, Some(2), dir.path(), None, since, true, &[]).unwrap();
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
        let id = capture.save(dir.path(), "i", "n", 1, Utc::now(), Some(1), dir.path(), None, since, true, &[]).unwrap();
        assert_eq!(load(dir.path(), &id).unwrap().crash_report.as_deref(), Some("Minecraft crash report"));
        let outside = dir.path().join("crash-outside.txt");
        std::fs::write(&outside, "other").unwrap();
        assert!(minecraft_report(dir.path(), &[outside.display().to_string()], since).unwrap().is_none());
        let overlap = capture.save(dir.path(), "i", "n", 2, Utc::now(), Some(1), dir.path(), None, since, false, &[]).unwrap();
        assert!(load(dir.path(), &overlap).unwrap().crash_report.is_none());
        assert!(report_name(dir.path(), "../other/crash-reports/crash-escape.txt").is_none());
        assert!(report_name(dir.path(), "//foreign/crash-reports/crash-escape.txt").is_none());
        assert!(report_name(dir.path(), "crash-reports/../crash-escape.txt").is_none());
    }

    #[test]
    fn report_is_pid_bound_fresh_and_redacted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hs_err_pid42.log");
        std::fs::write(&path, "password fixture-secret").unwrap();
        let since = SystemTime::now() - Duration::from_secs(5);
        let (report, _, _) = read_report(&path, since, &["fixture-secret".into()]).unwrap();
        assert!(!report.unwrap().contains("fixture-secret"));
        assert!(read_report(&path, SystemTime::now() + Duration::from_secs(5), &[]).unwrap().0.is_none());
    }

    #[test]
    fn listing_reads_only_metadata_and_preserves_legacy_records() {
        let dir = tempfile::tempdir().unwrap();
        let capture = Capture::new(dir.path()).unwrap();
        capture.line("new log");
        let id = capture.save(dir.path(), "i", "n", 1, Utc::now(), Some(1), dir.path(), None, SystemTime::now(), true, &[]).unwrap();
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
        let id = capture.save(dir.path(), "i", "n", 1, Utc::now(), Some(1), dir.path(), None, SystemTime::now(), true, &[]).unwrap();
        let record = load(dir.path(), &id).unwrap();
        assert!(!record.entry.log_truncated);
        assert_eq!(record.log, format!("{input}\n"));
    }

    #[test]
    fn truncated_ring_never_exposes_fragment_of_sensitive_line() {
        let dir = tempfile::tempdir().unwrap();
        let capture = Capture::new(dir.path()).unwrap();
        capture.line("startup");
        capture.line(&format!("password = {}LEAK-ME", "x".repeat(MAX_LOG + 1)));
        capture.line("final error");
        let id = capture.save(dir.path(), "i", "n", 1, Utc::now(), Some(1), dir.path(), None, SystemTime::now(), true, &[]).unwrap();
        let record = load(dir.path(), &id).unwrap();
        assert!(!record.log.contains("LEAK-ME"));
        assert!(!record.log.contains(&"x".repeat(100)));
        assert!(record.log.contains(TRUNCATION_MARKER));
        assert!(record.log.ends_with("final error\n"));
    }

    #[test]
    fn log_limit_is_bounded_and_flagged() {
        let dir = tempfile::tempdir().unwrap();
        let capture = Capture::new(dir.path()).unwrap();
        capture.line("startup context");
        capture.line(&"a".repeat(MAX_LOG + 1));
        capture.line(&mask_secrets("last failure fixture-secret", &["fixture-secret"]));
        let id = capture.save(dir.path(), "i", "n", 1, Utc::now(), Some(1), dir.path(), None, SystemTime::now(), true, &[]).unwrap();
        let record = load(dir.path(), &id).unwrap();
        assert!(record.entry.log_truncated);
        assert!(record.log.len() <= MAX_LOG);
        assert!(record.log.starts_with("startup context\n"));
        assert!(record.log.contains(TRUNCATION_MARKER));
        assert!(record.log.ends_with("last failure ***\n"));
        assert!(!record.log.contains("fixture-secret"));
    }
}
