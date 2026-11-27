use std::collections::HashMap;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State, ipc::Response};
use tauri_plugin_dialog::DialogExt;
use crate::error::{AppError, CommandResult};
use crate::state::AppState;

const MAX_JAR: u64 = 128 * 1024 * 1024;
const MAX_RESPONSE: usize = 8 * 1024 * 1024;

const GRANT_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_GRANTS: usize = 64;

struct Grant {
    canonical: PathBuf,
    metadata: Metadata,
    modified: SystemTime,
    file: Mutex<File>,
    expires: Instant,
}

#[derive(Default)]
struct Grants { entries: HashMap<PathBuf, Arc<Grant>> }
static GRANTS: OnceLock<Mutex<Grants>> = OnceLock::new();
static REAPER: OnceLock<()> = OnceLock::new();
fn grants() -> &'static Mutex<Grants> {
    let registry = GRANTS.get_or_init(|| Mutex::new(Grants::default()));
    REAPER.get_or_init(|| {
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_secs(60));
            let Some(registry) = GRANTS.get() else { continue };
            match registry.lock() {
                Ok(mut grants) => grants.entries.retain(|_, grant| grant.expires > Instant::now()),
                Err(_) => { tracing::warn!("cannot clean up expired JAR grants"); break; }
            }
        });
    });
    registry
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    if !a.is_file() || !b.is_file() || a.len() != b.len() || a.modified().ok() != b.modified().ok() { return false; }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if a.dev() != b.dev() || a.ino() != b.ino() { return false; }
    }
    true
}

impl Grants {
    fn register(&mut self, path: &Path) -> CommandResult<()> {
        if !path.is_absolute() || path.extension().and_then(|s| s.to_str()).is_none_or(|s| !s.eq_ignore_ascii_case("jar")) {
            return Err(AppError::new("Expected an absolute JAR path"));
        }
        let before = std::fs::symlink_metadata(path)?;
        if !before.is_file() { return Err(AppError::new("Expected a regular JAR file")); }
        let canonical = path.canonicalize()?;
        let mut options = OpenOptions::new();
        options.read(true);
        // Retaining this handle prevents replacement or modification on Windows for the grant lifetime.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1); // FILE_SHARE_READ
        }
        let file = options.open(path)?;
        let metadata = file.metadata()?;
        let modified = metadata.modified()?;
        if !same_file(&before, &metadata) || !same_file(&metadata, &std::fs::symlink_metadata(path)?) || path.canonicalize()? != canonical {
            return Err(AppError::new("JAR changed while granting access"));
        }
        let now = Instant::now();
        self.entries.retain(|_, grant| grant.expires > now);
        if !self.entries.contains_key(path) && self.entries.len() >= MAX_GRANTS {
            if let Some(oldest) = self.entries.iter().min_by_key(|(_, grant)| grant.expires).map(|(path, _)| path.clone()) { self.entries.remove(&oldest); }
        }
        self.entries.insert(path.to_owned(), Arc::new(Grant { canonical, metadata, modified, file: Mutex::new(file), expires: now + GRANT_TTL }));
        Ok(())
    }

    fn get(&mut self, path: &Path) -> Option<Arc<Grant>> {
        let now = Instant::now();
        self.entries.retain(|_, grant| grant.expires > now);
        self.entries.get(path).cloned()
    }
}

/// Records only paths delivered by Tauri's native drop event, not paths claimed by the webview.
pub(crate) fn grant_dropped_jars(paths: &[PathBuf]) {
    let Ok(mut grants) = grants().lock() else { tracing::warn!("cannot lock JAR grants"); return };
    for path in paths.iter().take(MAX_GRANTS) {
        if let Err(error) = grants.register(path) { tracing::debug!("cannot grant dropped JAR: {error}"); }
    }
}

fn verify_grant(path: &Path, grant: &Grant, file: &File) -> CommandResult<()> {
    if path.canonicalize()? != grant.canonical || !same_file(&grant.metadata, &std::fs::symlink_metadata(path)?) || !same_file(&grant.metadata, &file.metadata()?) || file.metadata()?.modified()? != grant.modified {
        return Err(AppError::new("Granted JAR changed; select it again"));
    }
    Ok(())
}

/// Reads an already approved JAR. `None` means no live grant; changed files return an error.
/// Call from a blocking thread, not the window event loop.
pub(crate) fn read_granted_jar(path: &Path, limit: usize) -> CommandResult<Option<Vec<u8>>> {
    let grant = grants().lock().map_err(|_| AppError::new("Cannot lock JAR grants"))?.get(path);
    let Some(grant) = grant else { return Ok(None) };
    let mut file = grant.file.lock().map_err(|_| AppError::new("Cannot lock granted JAR"))?;
    verify_grant(path, &grant, &file)?;
    if grant.metadata.len() > limit as u64 { return Err(AppError::new("JAR exceeds size limit")); }
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    (&mut *file).take((limit as u64).saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() > limit { return Err(AppError::new("JAR exceeds size limit")); }
    verify_grant(path, &grant, &file)?;
    Ok(Some(bytes))
}

/// Uses a native drop grant or asks the user to select exactly the requested JAR.
#[tauri::command]
pub async fn migrator_pick_jar(app: AppHandle, path: String) -> CommandResult<Response> {
    tokio::task::spawn_blocking(move || -> CommandResult<Response> {
        let expected = PathBuf::from(path);
        if let Some(bytes) = read_granted_jar(&expected, MAX_JAR as usize)? { return Ok(Response::new(bytes)); }
        let selected = app.dialog().file().add_filter("Minecraft mod", &["jar"]).blocking_pick_file()
            .ok_or_else(|| AppError::new("No JAR selected"))?.into_path()?;
        if selected != expected { return Err(AppError::new("Select the requested regular JAR file")); }
        grants().lock().map_err(|_| AppError::new("Cannot lock JAR grants"))?.register(&selected)?;
        let bytes = read_granted_jar(&selected, MAX_JAR as usize)?.ok_or_else(|| AppError::new("JAR grant expired"))?;
        Ok(Response::new(bytes))
    }).await?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request { method: String, url: String, headers: Vec<(String, String)>, body: Vec<u8>, max_bytes: usize }
#[derive(Serialize)]
pub struct Reply { status: u16, headers: Vec<(String, String)>, body: Vec<u8> }

#[tauri::command]
pub async fn migrator_catalog_request(state: State<'_, AppState>, request: Request) -> CommandResult<Reply> {
    let url = reqwest::Url::parse(&request.url).map_err(|_| AppError::new("Invalid catalog URL"))?;
    let host_owned = url.host_str().unwrap_or("").to_owned();
    let host = host_owned.as_str();
    if url.scheme() != "https" || url.port().is_some() || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some()
        || !matches!(host, "api.modrinth.com" | "api.curseforge.com") {
        return Err(AppError::new("Unapproved catalog URL"));
    }
    let post = request.method == "POST";
    if post {
        let value: serde_json::Value = serde_json::from_slice(&request.body).map_err(|_| AppError::new("Invalid catalog request"))?;
        let valid = if host == "api.modrinth.com" && url.path() == "/v2/version_files" {
            value.as_object().is_some_and(|o| o.len() == 2) && value["algorithm"] == "sha512"
                && value["hashes"].as_array().is_some_and(|a| a.len() <= 10000 && a.iter().all(|v| v.as_str().is_some_and(|s| s.len() == 128 && s.bytes().all(|b| b.is_ascii_hexdigit()))))
        } else if host == "api.curseforge.com" && url.path() == "/v1/fingerprints/432" {
            value.as_object().is_some_and(|o| o.len() == 1) && value["fingerprints"].as_array().is_some_and(|a| a.len() <= 10000 && a.iter().all(|v| v.as_u64().is_some_and(|n| n <= u32::MAX as u64)))
        } else { false };
        if !valid || url.query().is_some() { return Err(AppError::new("Invalid catalog identification request")); }
    } else {
        let parts: Vec<_> = url.path().split('/').collect();
        let valid_id = |s: &str| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        let endpoint = match parts.as_slice() {
            ["", "v2", "project", id, "version"] if host == "api.modrinth.com" && valid_id(id) => 1,
            ["", "v2", "version", id] if host == "api.modrinth.com" && valid_id(id) => 2,
            ["", "v1", "mods", id, "files"] if host == "api.curseforge.com" && valid_id(id) => 3,
            _ => 0,
        };
        let valid_query = url.query_pairs().all(|(key, value)| {
            let allowed = match endpoint {
                1 => matches!(key.as_ref(), "game_versions" | "loaders"),
                3 => matches!(key.as_ref(), "gameVersion" | "modLoaderType" | "pageSize" | "index"),
                _ => false,
            };
            allowed && value.len() <= 64 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_[]\"".contains(&b))
        });
        if request.method != "GET" || !request.body.is_empty() || endpoint == 0 || !valid_query {
            return Err(AppError::new("Unapproved catalog operation"));
        }
    }
    if request.max_bytes == 0 || request.max_bytes > MAX_RESPONSE { return Err(AppError::new("Invalid catalog response limit")); }
    let proxy = k0t1k_core::settings::GlobalSettings::load(&state.paths)?.proxy;
    let auth = if proxy.enabled { k0t1k_core::proxy_auth::load(&state.paths, &proxy)? } else { None };
    let mut client = reqwest::Client::builder().no_proxy().user_agent("k0t1k-launcher/modpacks-migrator").redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(45));
    if let Some(route) = proxy.http_proxy(auth.as_ref())? { client = client.proxy(route); }
    let client = client.build()?;
    let mut builder = if post { client.post(url) } else { client.get(url) };
    for (name, value) in request.headers {
        if name.eq_ignore_ascii_case("content-type") && value == "application/json" { builder = builder.header(reqwest::header::CONTENT_TYPE, value); }
        else if name.eq_ignore_ascii_case("x-api-key") && host == "api.curseforge.com" { builder = builder.header("x-api-key", value); }
        else if !name.eq_ignore_ascii_case("user-agent") { return Err(AppError::new("Unapproved catalog header")); }
    }
    let mut response = builder.body(request.body).send().await?;
    let status = response.status().as_u16();
    let headers = response.headers().iter().filter_map(|(k,v)| v.to_str().ok().map(|s| (k.to_string(), s.to_owned()))).collect();
    if response.content_length().is_some_and(|n| n > request.max_bytes as u64) { return Err(AppError::new("Catalog response exceeds limit")); }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > request.max_bytes { return Err(AppError::new("Catalog response exceeds limit")); }
        body.extend_from_slice(&chunk);
    }
    Ok(Reply { status, headers, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_granted_regular_jars_can_be_read_and_size_is_limited() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("example.jar");
        let other = dir.path().join("other.jar");
        let text = dir.path().join("not-a-jar.txt");
        std::fs::write(&jar, b"sample").unwrap();
        std::fs::write(&other, b"other").unwrap();
        std::fs::write(&text, b"text").unwrap();
        assert!(read_granted_jar(&jar, 100).unwrap().is_none());
        grant_dropped_jars(&[jar.clone(), text.clone()]);
        assert_eq!(read_granted_jar(&jar, 100).unwrap().unwrap(), b"sample");
        assert!(read_granted_jar(&jar, 5).is_err());
        assert!(read_granted_jar(&other, 100).unwrap().is_none());
        assert!(read_granted_jar(&text, 100).unwrap().is_none());
        grants().lock().unwrap().entries.remove(&jar);
    }

    #[test]
    fn expired_and_excess_grants_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Grants::default();
        let first = dir.path().join("first.jar");
        std::fs::write(&first, b"first").unwrap();
        registry.register(&first).unwrap();
        Arc::get_mut(registry.entries.get_mut(&first).unwrap()).unwrap().expires = Instant::now() - Duration::from_secs(1);
        assert!(registry.get(&first).is_none());
        for i in 0..=MAX_GRANTS {
            let path = dir.path().join(format!("{i}.jar"));
            std::fs::write(&path, b"x").unwrap();
            registry.register(&path).unwrap();
        }
        assert_eq!(registry.entries.len(), MAX_GRANTS);
        assert!(registry.get(&dir.path().join("0.jar")).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn replacement_and_symlink_are_not_authorized() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("original.jar");
        let replacement = dir.path().join("replacement.jar");
        let link = dir.path().join("link.jar");
        std::fs::write(&jar, b"approved").unwrap();
        std::fs::write(&replacement, b"replaced").unwrap();
        symlink(&replacement, &link).unwrap();
        grant_dropped_jars(&[jar.clone(), link.clone()]);
        assert!(read_granted_jar(&link, 100).unwrap().is_none());
        std::fs::rename(&replacement, &jar).unwrap();
        assert!(read_granted_jar(&jar, 100).is_err());
        std::fs::remove_file(&jar).unwrap();
        assert!(read_granted_jar(&jar, 100).is_err());
    }
}
