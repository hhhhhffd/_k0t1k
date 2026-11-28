//! Bounded, launcher-owned chat history. Workshop checkpoints are owned by the workbench.
use crate::{
    error::{AppError, CommandResult},
    state::AppState,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use tauri::State;
use uuid::Uuid;

const MAX_FILE: u64 = 16 * 1024 * 1024;
const MAX_HEADER: u64 = 8 * 1024;
const MAX_TITLE: usize = 512;
const MAX_DRAFT: usize = 1024 * 1024;
const MARKER: &[u8] = b"_k0t1k launcher data directory v1\n";
static LOCK: Mutex<()> = Mutex::new(());
static PROCESS: OnceLock<String> = OnceLock::new();
fn process() -> &'static str {
    PROCESS.get_or_init(|| Uuid::new_v4().to_string())
}
fn invalid(s: impl Into<String>) -> AppError {
    AppError::new(s)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionData {
    draft: String,
    messages: Vec<Turn>,
    selected: Option<Vec<FileKind>>,
    attachment_source: Option<String>,
    target: Option<Target>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    role: Role,
    content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attachments: Option<Vec<Attachment>>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attachment {
    kind: FileKind,
    name: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Role {
    User,
    Assistant,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum FileKind {
    Report,
    Log,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Target {
    minecraft: String,
    loader: Loader,
    loader_version: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Loader {
    Fabric,
    Quilt,
    Forge,
    NeoForge,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Workshop,
    Crash,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    version: u8,
    id: String,
    kind: Kind,
    source: Option<String>,
    title: String,
    updated_at: String,
    revision: u64,
    process: Option<String>,
    data: SessionData,
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Summary {
    id: String,
    kind: Kind,
    source: Option<String>,
    title: String,
    updated_at: String,
}
#[derive(Serialize)]
pub struct SessionListing {
    sessions: Vec<Summary>,
    errors: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    header: Summary,
    record: Record,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    header: Summary,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    #[serde(flatten)]
    summary: Summary,
    revision: u64,
    source_available: bool,
    data: SessionData,
}
impl Record {
    fn summary(&self) -> Summary {
        Summary {
            id: self.id.clone(),
            kind: self.kind.clone(),
            source: self.source.clone(),
            title: self.title.clone(),
            updated_at: self.updated_at.clone(),
        }
    }
    fn view(self) -> Session {
        let available = !self
            .source
            .as_deref()
            .is_some_and(|s| s.starts_with("live:"))
            || self.process.as_deref() == Some(process());
        Session {
            summary: self.summary(),
            revision: self.revision,
            source_available: available,
            data: self.data,
        }
    }
}
fn valid_source(s: &str, live: bool) -> bool {
    if let Some(id) = s.strip_prefix("archive:") {
        !id.is_empty()
            && id.len() <= 80
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    } else if live {
        s.strip_prefix("live:").is_some_and(|id| {
            !id.is_empty()
                && id.bytes().all(|c| c.is_ascii_digit())
                && (id == "0" || !id.starts_with('0'))
                && id.parse::<u64>().is_ok()
        })
    } else {
        false
    }
}
fn validate(r: &Record) -> CommandResult<()> {
    if r.version != 1 || !valid_id(&r.id) {
        return Err(invalid("Invalid chat session record"));
    }
    if r.title.len() > MAX_TITLE || r.data.draft.len() > MAX_DRAFT {
        return Err(invalid(
            "Chat title or draft is too large; shorten it before saving",
        ));
    }
    if (r.kind == Kind::Workshop && (r.source.is_some() || !r.data.messages.is_empty()))
        || (r.kind == Kind::Crash && !r.source.as_deref().is_some_and(|s| valid_source(s, true)))
    {
        return Err(invalid(
            "Invalid chat session kind, source or workshop messages",
        ));
    }
    if r.data
        .attachment_source
        .as_deref()
        .is_some_and(|s| !valid_source(s, false))
    {
        return Err(invalid("Attachment source must be a stable archive source"));
    }
    for turn in &r.data.messages {
        if let Some(items) = &turn.attachments {
            for item in items {
                if item.name.is_empty()
                    || item.name.len() > 512
                    || item.name.contains(['/', '\\', ':'])
                    || item.name.chars().any(char::is_control)
                {
                    return Err(invalid("Invalid attachment name"));
                }
            }
        }
    }
    Ok(())
}
fn valid_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|u| u.get_version_num() == 4 && u.to_string() == id)
}
fn safe_meta(path: &Path, directory: bool) -> CommandResult<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    if m.file_type().is_symlink() || reparse || if directory { !m.is_dir() } else { !m.is_file() } {
        return Err(invalid(format!(
            "Unsafe chat session path: {}",
            path.display()
        )));
    }
    Ok(m)
}
fn marked(path: &Path) -> CommandResult<()> {
    safe_meta(path, true)?;
    let marker = path.join(".k0t1k-owned");
    if safe_meta(&marker, false)?.len() != MARKER.len() as u64 || fs::read(marker)? != MARKER {
        return Err(invalid("Chat session directory is not launcher-owned"));
    }
    Ok(())
}
fn base(root: &Path) -> CommandResult<PathBuf> {
    let dir = root.join("chat-sessions");
    k0t1k_core::placement::create_owned_directory(&dir)?;
    marked(&dir)?;
    Ok(dir)
}
fn session_dir(root: &Path, id: &str) -> CommandResult<PathBuf> {
    if !valid_id(id) {
        return Err(invalid("Invalid chat session id"));
    }
    let dir = base(root)?.join(id);
    marked(&dir)?;
    Ok(dir)
}
fn read_record(root: &Path, id: &str) -> CommandResult<Record> {
    let path = session_dir(root, id)?.join("session.json");
    if safe_meta(&path, false)?.len() > MAX_FILE {
        return Err(invalid("Chat session exceeds 16 MiB limit"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(invalid("Chat session exceeds 16 MiB limit"));
    }
    let envelope: Envelope = serde_json::from_slice(&bytes)?;
    let record = envelope.record;
    validate(&record)?;
    if envelope.header != record.summary() {
        return Err(invalid("Chat session header mismatch"));
    }
    if record.id != id {
        return Err(invalid("Chat session id mismatch"));
    }
    Ok(record)
}
fn write_record(dir: &Path, record: &Record) -> CommandResult<()> {
    validate(record)?;
    let header = serde_json::to_vec(&record.summary())?;
    let body = serde_json::to_vec(record)?;
    let mut bytes = Vec::with_capacity(header.len() + body.len() + 24);
    bytes.extend_from_slice(b"{\"header\":");
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(b",\n\"record\":");
    bytes.extend_from_slice(&body);
    bytes.push(b'}');
    if bytes.len() as u64 > MAX_FILE {
        return Err(invalid(
            "Chat session exceeds 16 MiB; start a new chat to continue",
        ));
    }
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(dir.join("session.json"))
        .map_err(|e| invalid(format!("Cannot replace chat session: {e}")))?;
    Ok(())
}
/// Returns only an existing, marked workshop session directory, never a caller-supplied path.
pub(crate) fn workshop_dir(root: &Path, id: &str) -> CommandResult<PathBuf> {
    let record = read_record(root, id)?;
    if record.kind != Kind::Workshop {
        return Err(invalid("Not a workshop session"));
    }
    session_dir(root, id)
}
fn create(
    root: &Path,
    kind: Kind,
    source: Option<String>,
    title: String,
) -> CommandResult<Session> {
    let _guard = LOCK
        .lock()
        .map_err(|_| invalid("Chat session lock poisoned"))?;
    let id = Uuid::new_v4().to_string();
    let record = Record {
        version: 1,
        id: id.clone(),
        kind,
        process: source
            .as_deref()
            .filter(|s| s.starts_with("live:"))
            .map(|_| process().to_owned()),
        source,
        title,
        updated_at: chrono::Utc::now().to_rfc3339(),
        revision: 0,
        data: SessionData {
            draft: String::new(),
            messages: vec![],
            selected: None,
            attachment_source: None,
            target: None,
        },
    };
    validate(&record)?;
    let dir = base(root)?.join(&id);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(&dir)?;
    let result = (|| -> CommandResult<()> {
        fs::write(dir.join(".k0t1k-owned"), MARKER)?;
        write_record(&dir, &record)
    })();
    if let Err(error) = result {
        if let Err(cleanup) = fs::remove_dir_all(&dir) {
            return Err(invalid(format!(
                "{error}; cannot clean up failed session creation: {cleanup}"
            )));
        }
        return Err(error);
    }
    Ok(record.view())
}
#[cfg(test)]
pub(crate) fn create_workshop_fixture(root: &Path) -> CommandResult<String> {
    Ok(create(root, Kind::Workshop, None, "Test".into())?
        .summary
        .id)
}
fn load(root: &Path, id: &str) -> CommandResult<Session> {
    let _guard = LOCK
        .lock()
        .map_err(|_| invalid("Chat session lock poisoned"))?;
    Ok(read_record(root, id)?.view())
}
fn save(
    root: &Path,
    id: &str,
    revision: u64,
    data: SessionData,
    title: String,
) -> CommandResult<Session> {
    let _guard = LOCK
        .lock()
        .map_err(|_| invalid("Chat session lock poisoned"))?;
    let mut r = read_record(root, id)?;
    if r.revision != revision {
        return Err(invalid("Chat session changed; reload before saving"));
    }
    r.revision = r
        .revision
        .checked_add(1)
        .ok_or_else(|| invalid("Chat session revision exhausted"))?;
    r.data = data;
    r.title = title;
    r.updated_at = chrono::Utc::now().to_rfc3339();
    write_record(&session_dir(root, id)?, &r)?;
    Ok(r.view())
}
fn read_summary(root: &Path, id: &str) -> CommandResult<Summary> {
    let path = session_dir(root, id)?.join("session.json");
    if safe_meta(&path, false)?.len() > MAX_FILE {
        return Err(invalid("Chat session exceeds 16 MiB limit"));
    }
    // The first line is a bounded JSON header, not a separate index that can get out of sync.
    let mut line = Vec::new();
    BufReader::new(fs::File::open(path)?.take(MAX_HEADER)).read_until(b'\n', &mut line)?;
    if !line.ends_with(b",\n") {
        return Err(invalid("Invalid or oversized chat session header"));
    }
    line.truncate(line.len() - 2);
    line.push(b'}');
    let summary = serde_json::from_slice::<Header>(&line)?.header;
    if summary.id != id
        || summary.title.len() > MAX_TITLE
        || chrono::DateTime::parse_from_rfc3339(&summary.updated_at).is_err()
        || (summary.kind == Kind::Workshop && summary.source.is_some())
        || (summary.kind == Kind::Crash
            && !summary
                .source
                .as_deref()
                .is_some_and(|s| valid_source(s, true)))
    {
        return Err(invalid("Invalid chat session header"));
    }
    Ok(summary)
}
fn list(root: &Path) -> CommandResult<SessionListing> {
    let _guard = LOCK
        .lock()
        .map_err(|_| invalid("Chat session lock poisoned"))?;
    let mut listing = SessionListing {
        sessions: Vec::new(),
        errors: Vec::new(),
    };
    for entry in fs::read_dir(base(root)?)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|name| valid_id(name)) else {
            continue;
        };
        match read_summary(root, name) {
            Ok(summary) => listing.sessions.push(summary),
            Err(error) => listing.errors.push(format!("Chat session {name}: {error}")),
        }
    }
    listing
        .sessions
        .sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    listing.errors.sort();
    Ok(listing)
}
fn remove(root: &Path, id: &str, revision: u64) -> CommandResult<()> {
    let _guard = LOCK
        .lock()
        .map_err(|_| invalid("Chat session lock poisoned"))?;
    let record = read_record(root, id)?;
    if record.revision != revision {
        return Err(invalid("Chat session changed; reload before deleting"));
    }
    let dir = session_dir(root, id)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name != ".k0t1k-owned"
            && name != "session.json"
            && !(name == "workshop.zip" && record.kind == Kind::Workshop)
        {
            return Err(invalid(format!(
                "Unexpected file in chat session; move it before deleting: {}",
                entry.path().display()
            )));
        }
        safe_meta(&entry.path(), false)?;
        names.push(name);
    }
    // Rename first while the workbench lock is held; no future checkpoint can target this id.
    let tomb = base(root)?.join(format!(".deleted-{}", Uuid::new_v4()));
    fs::rename(dir, &tomb)?;
    for name in names {
        let path = tomb.join(name);
        safe_meta(&path, false)?;
        fs::remove_file(path)?;
    }
    fs::remove_dir(tomb)?;
    Ok(())
}
#[tauri::command]
pub fn chat_session_list(state: State<'_, AppState>) -> CommandResult<SessionListing> {
    list(state.paths.root())
}
#[tauri::command]
pub fn chat_session_create(
    state: State<'_, AppState>,
    kind: Kind,
    source: Option<String>,
    title: String,
) -> CommandResult<Session> {
    create(state.paths.root(), kind, source, title)
}
#[tauri::command]
pub fn chat_session_load(state: State<'_, AppState>, id: String) -> CommandResult<Session> {
    load(state.paths.root(), &id)
}
#[tauri::command]
pub fn chat_session_save(
    state: State<'_, AppState>,
    id: String,
    revision: u64,
    data: SessionData,
    title: String,
) -> CommandResult<Session> {
    save(state.paths.root(), &id, revision, data, title)
}
#[tauri::command]
pub fn chat_session_remove(
    state: State<'_, AppState>,
    desk: State<'_, Mutex<crate::java_workbench::Desk>>,
    id: String,
    revision: u64,
) -> CommandResult<()> {
    let desk = desk.lock().map_err(|_| invalid("Workshop lock poisoned"))?;
    if desk.uses_session(&id) {
        return Err(invalid(
            "Deactivate the workshop session before deleting it",
        ));
    }
    remove(state.paths.root(), &id, revision)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn crash(root: &Path, source: &str) -> Session {
        create(root, Kind::Crash, Some(source.into()), "Chat".into()).unwrap()
    }
    #[test]
    fn independent_saves_reopen_conflicts_and_delete() {
        let root = tempfile::tempdir().unwrap();
        let a = crash(root.path(), "archive:first");
        let b = crash(root.path(), "archive:second");
        let mut data = a.data.clone();
        data.draft = "first".into();
        let a1 = save(root.path(), &a.summary.id, 0, data.clone(), "A".into()).unwrap();
        data.draft = "second".into();
        let b1 = save(root.path(), &b.summary.id, 0, data, "B".into()).unwrap();
        assert!(
            save(
                root.path(),
                &a.summary.id,
                0,
                a.data.clone(),
                "stale".into()
            )
            .is_err()
        );
        assert!(remove(root.path(), &b.summary.id, 0).is_err());
        assert_eq!(
            load(root.path(), &a.summary.id).unwrap().data.draft,
            "first"
        );
        assert_eq!(
            load(root.path(), &b.summary.id).unwrap().data.draft,
            "second"
        );
        assert_eq!(list(root.path()).unwrap().sessions.len(), 2);
        remove(root.path(), &a.summary.id, a1.revision).unwrap();
        assert_eq!(
            load(root.path(), &b.summary.id).unwrap().revision,
            b1.revision
        );
        assert!(load(root.path(), &a.summary.id).is_err());
    }
    #[test]
    fn invalid_sources_limits_and_workshop() {
        let root = tempfile::tempdir().unwrap();
        assert!(create(root.path(), Kind::Crash, Some("live:01".into()), "x".into()).is_err());
        let session = create(root.path(), Kind::Workshop, None, "x".into()).unwrap();
        assert!(workshop_dir(root.path(), &session.summary.id).is_ok());
        assert!(workshop_dir(root.path(), "../outside").is_err());
        let mut data = session.data.clone();
        data.draft = "x".repeat(MAX_DRAFT + 1);
        assert!(save(root.path(), &session.summary.id, 0, data, "x".into()).is_err());
        assert_eq!(load(root.path(), &session.summary.id).unwrap().revision, 0);
        let mut data = session.data.clone();
        data.attachment_source = Some("live:1".into());
        assert!(save(root.path(), &session.summary.id, 0, data, "x".into()).is_err());
        let mut data = session.data;
        data.messages.push(Turn {
            role: Role::User,
            content: "x".into(),
            attachments: None,
        });
        assert!(save(root.path(), &session.summary.id, 0, data, "x".into()).is_err());
    }
    #[test]
    fn old_live_marker_and_corruption_are_visible() {
        let root = tempfile::tempdir().unwrap();
        assert!(list(root.path()).unwrap().sessions.is_empty());
        let live = crash(root.path(), "live:42");
        assert!(
            load(root.path(), &live.summary.id)
                .unwrap()
                .source_available
        );
        let mut record = read_record(root.path(), &live.summary.id).unwrap();
        record.process = Some(Uuid::new_v4().to_string());
        write_record(
            &session_dir(root.path(), &live.summary.id).unwrap(),
            &record,
        )
        .unwrap();
        assert!(
            !load(root.path(), &live.summary.id)
                .unwrap()
                .source_available
        );
        fs::write(
            session_dir(root.path(), &live.summary.id)
                .unwrap()
                .join("session.json"),
            b"{",
        )
        .unwrap();
        assert!(load(root.path(), &live.summary.id).is_err());
        let listing = list(root.path()).unwrap();
        assert!(listing.sessions.is_empty());
        assert_eq!(listing.errors.len(), 1);
    }
    #[cfg(unix)]
    #[test]
    fn symlink_session_is_rejected() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4().to_string();
        symlink(outside.path(), base(root.path()).unwrap().join(&id)).unwrap();
        assert!(load(root.path(), &id).is_err());
        assert!(remove(root.path(), &id, 0).is_err());
        assert!(outside.path().exists());
    }
    #[test]
    fn deletion_refuses_unexpected_user_files() {
        let root = tempfile::tempdir().unwrap();
        let session = crash(root.path(), "archive:test");
        let dir = session_dir(root.path(), &session.summary.id).unwrap();
        fs::write(dir.join("notes.txt"), "user data").unwrap();
        assert!(remove(root.path(), &session.summary.id, 0).is_err());
        assert_eq!(
            fs::read_to_string(dir.join("notes.txt")).unwrap(),
            "user data"
        );
        assert!(load(root.path(), &session.summary.id).is_ok());
    }
    #[test]
    fn list_isolates_bad_headers_and_does_not_read_the_body() {
        let root = tempfile::tempdir().unwrap();
        let good = crash(root.path(), "archive:good");
        let bad = crash(root.path(), "archive:bad");
        let good = save(root.path(), &good.summary.id, 0, good.data, "kept".into()).unwrap();
        let bad_dir = session_dir(root.path(), &bad.summary.id).unwrap();
        fs::write(bad_dir.join("session.json"), b"not json\n").unwrap();
        fs::write(base(root.path()).unwrap().join(".DS_Store"), b"foreign").unwrap();
        fs::create_dir(base(root.path()).unwrap().join(".deleted-leftover")).unwrap();
        let listing = list(root.path()).unwrap();
        assert_eq!(listing.sessions.len(), 1);
        assert_eq!(listing.sessions[0].id, good.summary.id);
        assert_eq!(listing.errors.len(), 1);
        assert_eq!(load(root.path(), &good.summary.id).unwrap().revision, 1);
        // Listing can consume just the header even when the body is not valid JSON.
        let path = session_dir(root.path(), &good.summary.id)
            .unwrap()
            .join("session.json");
        let bytes = fs::read(&path).unwrap();
        let end = bytes.iter().position(|b| *b == b'\n').unwrap();
        let mut header_only = bytes[..=end].to_vec();
        header_only.extend_from_slice(&vec![b'x'; 2 * 1024 * 1024]);
        fs::write(path, header_only).unwrap();
        assert_eq!(list(root.path()).unwrap().sessions.len(), 1);
        assert!(load(root.path(), &good.summary.id).is_err());
    }
    /// Exercises the real provider, persistence and resume path with an isolated synthetic profile.
    #[tokio::test]
    #[ignore = "requires an already installed local Ollama model on loopback"]
    async fn local_ollama_continues_reopened_chat() {
        use crate::ai::crash_chat::send_turn;
        use crate::datadir::{DataDirSource, DataLocation};
        let model =
            std::env::var("K0T1K_TEST_OLLAMA_MODEL").expect("choose an installed local model");
        assert!(!model.to_ascii_lowercase().contains("cloud"));
        let endpoint = "http://127.0.0.1:11434/api/chat";
        let root = tempfile::tempdir().unwrap();
        let paths = k0t1k_core::paths::Paths::new(root.path());
        k0t1k_core::ai::write_settings(
            &paths,
            &serde_json::json!({"provider":"ollama", "model":model, "endpoint":endpoint}),
        )
        .unwrap();
        let app = || {
            AppState::new(DataLocation {
                root: root.path().into(),
                exe_dir: root.path().into(),
                source: DataDirSource::Custom,
            })
            .unwrap()
        };
        let source = "archive:synthetic-resume";
        let marker = format!("HIST-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let id = {
            let state = app();
            let session = crash(root.path(), source);
            let question = format!(
                "The diagnostic marker for this Minecraft crash is {marker}. Acknowledge with OK."
            );
            let answer = send_turn(
                &state,
                source.into(),
                vec![],
                vec![],
                question.clone(),
                endpoint.into(),
                model.clone(),
                "en".into(),
            )
            .await
            .unwrap();
            let mut data = session.data;
            data.draft = "What was the diagnostic marker? Return it verbatim.".into();
            data.messages = vec![
                Turn {
                    role: Role::User,
                    content: question,
                    attachments: None,
                },
                Turn {
                    role: Role::Assistant,
                    content: answer,
                    attachments: None,
                },
            ];
            save(
                root.path(),
                &session.summary.id,
                session.revision,
                data,
                "Synthetic history".into(),
            )
            .unwrap()
            .summary
            .id
        };
        // Nothing from the first app state or its in-memory conversation is passed to the model.
        let restored = load(root.path(), &id).unwrap();
        let history = restored
            .data
            .messages
            .iter()
            .map(|turn| {
                serde_json::from_value(
                    serde_json::json!({"role": turn.role, "content":turn.content}),
                )
                .unwrap()
            })
            .collect();
        let response = send_turn(
            &app(),
            restored.summary.source.unwrap(),
            vec![],
            history,
            restored.data.draft,
            endpoint.into(),
            model,
            "en".into(),
        )
        .await
        .unwrap();
        assert!(
            response.contains(&marker),
            "local model did not recall the synthetic marker from saved history"
        );
    }

    #[test]
    fn serialized_limit_does_not_replace_old_record() {
        let root = tempfile::tempdir().unwrap();
        let session = crash(root.path(), "archive:test");
        let mut data = session.data.clone();
        data.messages.push(Turn {
            role: Role::User,
            content: "x".repeat(MAX_FILE as usize),
            attachments: None,
        });
        assert!(save(root.path(), &session.summary.id, 0, data, "x".into()).is_err());
        assert_eq!(load(root.path(), &session.summary.id).unwrap().revision, 0);
    }
}
