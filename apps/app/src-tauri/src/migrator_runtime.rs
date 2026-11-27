use std::io::Read;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, ipc::Response};
use tauri_plugin_dialog::DialogExt;
use crate::error::{AppError, CommandResult};

const MAX_JAR: u64 = 128 * 1024 * 1024;
const MAX_RESPONSE: usize = 8 * 1024 * 1024;

/// The picker is the capability: the supplied path is never opened unless the user selects it.
#[tauri::command]
pub async fn migrator_pick_jar(app: AppHandle, path: String) -> CommandResult<Response> {
    tokio::task::spawn_blocking(move || -> CommandResult<Response> {
        let selected = app.dialog().file().add_filter("Minecraft mod", &["jar"]).blocking_pick_file()
            .ok_or_else(|| AppError::new("No JAR selected"))?.into_path()?;
        let expected = std::path::PathBuf::from(path);
        if selected != expected || !std::fs::symlink_metadata(&selected)?.is_file()
            || selected.extension().and_then(|s| s.to_str()).is_none_or(|s| !s.eq_ignore_ascii_case("jar")) {
            return Err(AppError::new("Select the requested regular JAR file"));
        }
        let file = std::fs::File::open(selected)?;
        if file.metadata()?.len() > MAX_JAR { return Err(AppError::new("JAR exceeds 128 MiB")); }
        let mut bytes = Vec::new();
        file.take(MAX_JAR + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_JAR { return Err(AppError::new("JAR exceeds 128 MiB")); }
        Ok(Response::new(bytes))
    }).await?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request { method: String, url: String, headers: Vec<(String, String)>, body: Vec<u8>, max_bytes: usize }
#[derive(Serialize)]
pub struct Reply { status: u16, headers: Vec<(String, String)>, body: Vec<u8> }

#[tauri::command]
pub async fn migrator_catalog_request(request: Request) -> CommandResult<Reply> {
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
    let client = reqwest::Client::builder().user_agent("k0t1k-launcher/modpacks-migrator").redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(45)).build()?;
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
