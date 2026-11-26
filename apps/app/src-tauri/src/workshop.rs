//! Ephemeral recipe workshop. No provider receives a mod file, and no project code runs on the host.
use std::io::{Read, Write};
use std::sync::Mutex;
use std::time::Duration;

use k0t1k_core::ai::{Message, Role};
use k0t1k_core::content::{Project as CatalogProject, modrinth::HashAlgorithm};
use k0t1k_core::workshop::{self, Blueprint, Project, Target};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::watch;

use crate::error::{AppError, CommandResult};
use crate::state::AppState;

type Session<'a> = State<'a, Mutex<Workshop>>;
#[derive(Default)]
pub struct Workshop {
    generation: u64,
    cancel: Option<watch::Sender<bool>>,
    project: Option<Project>,
    hashes: Option<(String, u32)>,
    info: Option<Info>,
    artifact: Option<Vec<u8>>,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    ticket: u64,
    name: String,
    recipes: Vec<String>,
    imported: bool,
    issue: Option<String>,
    built_for: Option<Target>,
}
impl Workshop {
    fn begin(&mut self) -> (u64, watch::Receiver<bool>) {
        self.invalidate();
        let (tx, rx) = watch::channel(false);
        self.cancel = Some(tx);
        (self.generation, rx)
    }
    fn invalidate(&mut self) {
        if let Some(tx) = self.cancel.take() {
            tx.send_replace(true);
        }
        self.generation = self.generation.wrapping_add(1);
    }
    fn store(
        &mut self,
        generation: u64,
        name: String,
        result: Result<Project, String>,
        hashes: Option<(String, u32)>,
    ) -> CommandResult<Info> {
        if generation != self.generation {
            return Err(changed());
        }
        let (project, issue) = match result {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e)),
        };
        let recipes = project
            .as_ref()
            .map(Project::recipe_previews)
            .unwrap_or_default();
        let info = Info {
            ticket: generation,
            name,
            recipes,
            imported: hashes.is_some(),
            issue,
            built_for: None,
        };
        self.project = project;
        self.artifact = None;
        self.hashes = hashes;
        self.info = Some(info.clone());
        Ok(info)
    }
    fn finish_build(&mut self, ticket: u64, target: Target, bytes: Vec<u8>) -> CommandResult<Info> {
        self.check(ticket)?;
        let info = self.info.as_mut().ok_or_else(changed)?;
        info.built_for = Some(target);
        self.artifact = Some(bytes);
        Ok(info.clone())
    }
    fn check(&self, ticket: u64) -> CommandResult<()> {
        if self.info.as_ref().is_some_and(|i| i.ticket == ticket) {
            Ok(())
        } else {
            Err(changed())
        }
    }
}
fn changed() -> AppError {
    AppError::new("The workshop changed; reopen its current project")
}
fn lock<'a>(s: &'a Session<'_>) -> std::sync::MutexGuard<'a, Workshop> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}
#[tauri::command]
pub fn workshop_status(session: Session<'_>) -> Option<Info> {
    lock(&session).info.clone()
}
#[tauri::command]
pub fn workshop_clear(session: Session<'_>) {
    let mut s = lock(&session);
    s.invalidate();
    s.project = None;
    s.artifact = None;
    s.hashes = None;
    s.info = None;
}

#[tauri::command]
pub async fn workshop_generate(
    state: State<'_, AppState>,
    session: Session<'_>,
    destination: String,
    model: String,
    description: String,
    target: Target,
) -> CommandResult<Info> {
    let text = description.trim();
    if text.is_empty() || text.chars().count() > 600 {
        return Err(AppError::new("Enter up to 600 characters"));
    }
    let (ticket, mut cancel) = lock(&session).begin();
    let project = tokio::select! {
        _ = cancel.changed() => return Err(changed()),
        result = generate_project(&state, &destination, &model, text) => result?,
    };
    let name = project.id().to_owned();
    let bytes = project.build(target)?;
    let mut session = lock(&session);
    session.store(ticket, name, Ok(project), None)?;
    session.finish_build(ticket, target, bytes)
}

async fn generate_project(
    state: &AppState,
    destination: &str,
    model: &str,
    description: &str,
) -> CommandResult<Project> {
    let messages = [
        Message { role: Role::System, content: r#"Represent the user’s requested shapeless crafting recipe exactly. Each ingredient has its own numeric count; the count on the recipe is the output count. All item IDs are namespaced vanilla Minecraft registry IDs. Lowercase mod and recipe IDs. A recipe may use up to nine input units total. Return only the project JSON. Example: two sticks make one torch: {"id":"torchcraft","recipes":[{"name":"torch","ingredients":[{"item":"minecraft:stick","count":2}],"item":"minecraft:torch","count":1}]}. If the request cannot be represented, return an empty recipes array."#.into() },
        Message { role: Role::User, content: description.into() },
    ];
    let schema = serde_json::json!({"type":"object","additionalProperties":false,"required":["id","recipes"],"properties":{
    "id":{"type":"string"},"recipes":{"type":"array","maxItems":8,"items":{"type":"object","additionalProperties":false,"required":["name","ingredients","item","count"],"properties":{
        "name":{"type":"string"},"ingredients":{"type":"array","minItems":1,"maxItems":9,"items":{"type":"object","additionalProperties":false,"required":["item","count"],"properties":{"item":{"type":"string"},"count":{"type":"integer","minimum":1,"maximum":9}}}},"item":{"type":"string"},"count":{"type":"integer","minimum":1,"maximum":64}
    }}}}});
    let answer =
        crate::ai::ask_with_destination(state, destination, model, &messages, 2048, Some(&schema))
            .await?;
    let raw = answer.trim();
    let raw = raw
        .strip_prefix("```json")
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(raw)
        .trim();
    let spec: Blueprint = serde_json::from_str(raw)
        .map_err(|_| AppError::new("The model did not return a recipe project"))?;
    Ok(Project::from_blueprint(spec)?)
}

#[tauri::command]
pub async fn workshop_import(app: AppHandle, session: Session<'_>) -> CommandResult<Option<Info>> {
    let (ticket, _cancel) = lock(&session).begin();
    let read = tokio::task::spawn_blocking(move || -> CommandResult<_> {
        let Some(chosen) = app
            .dialog()
            .file()
            .add_filter("Minecraft mod", &["jar"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = chosen.into_path()?;
        if !std::fs::symlink_metadata(&path)?.is_file()
            || path
                .extension()
                .and_then(|e| e.to_str())
                .is_none_or(|e| !e.eq_ignore_ascii_case("jar"))
        {
            return Err(AppError::new("Choose a regular JAR file"));
        }
        let file = std::fs::File::open(&path)?;
        if file.metadata()?.len() > workshop::MAX_JAR as u64 {
            return Err(AppError::new("JAR exceeds 32 MiB"));
        }
        let mut bytes = Vec::new();
        file.take(workshop::MAX_JAR as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > workshop::MAX_JAR {
            return Err(AppError::new("JAR exceeds 32 MiB"));
        }
        let hashes = workshop::fingerprints(&bytes);
        let project = Project::import(&bytes).map_err(|e| e.to_string());
        Ok(Some((
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            project,
            hashes,
        )))
    })
    .await??;
    read.map(|(name, p, h)| lock(&session).store(ticket, name, p, Some(h)))
        .transpose()
}

#[tauri::command]
pub async fn workshop_build(
    session: Session<'_>,
    ticket: u64,
    target: Target,
) -> CommandResult<Info> {
    let project = {
        let mut s = lock(&session);
        s.check(ticket)?;
        s.artifact = None;
        if let Some(info) = &mut s.info {
            info.built_for = None;
        }
        s.project
            .clone()
            .ok_or_else(|| AppError::new("No buildable recipe project"))?
    };
    let bytes = tokio::task::spawn_blocking(move || project.build(target)).await??;
    lock(&session).finish_build(ticket, target, bytes)
}

#[tauri::command]
pub async fn workshop_export(
    app: AppHandle,
    session: Session<'_>,
    ticket: u64,
    target: Target,
) -> CommandResult<bool> {
    let name = {
        let s = lock(&session);
        s.check(ticket)?;
        let project = s.project.as_ref().ok_or_else(changed)?;
        format!("{}-{}.jar", project.id(), target.version())
    };
    let dest = tokio::task::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_file_name(name)
            .add_filter("Minecraft mod", &["jar"])
            .blocking_save_file()
    })
    .await?;
    let Some(path) = dest else { return Ok(false) };
    let path = path.into_path()?;
    if path
        .extension()
        .and_then(|s| s.to_str())
        .is_none_or(|s| !s.eq_ignore_ascii_case("jar"))
    {
        return Err(AppError::new("Choose a new .jar filename"));
    }
    let s = lock(&session);
    s.check(ticket)?;
    if s.info.as_ref().and_then(|i| i.built_for) != Some(target) {
        return Err(changed());
    }
    let bytes = s.artifact.as_deref().ok_or_else(changed)?;
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    out.write_all(bytes)?;
    out.sync_all()?;
    Ok(true)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Origin {
    catalog: &'static str,
    title: String,
    sources: Option<String>,
}
fn origin(catalog: &'static str, p: CatalogProject) -> Origin {
    let sources = p.source_url.filter(|s| {
        reqwest::Url::parse(s).is_ok_and(|u| {
            u.scheme() == "https"
                && u.host_str().is_some()
                && u.username().is_empty()
                && u.password().is_none()
        })
    });
    Origin {
        catalog,
        title: p.title,
        sources,
    }
}
#[derive(Serialize)]
pub struct OriginReport {
    matches: Vec<Origin>,
    errors: Vec<String>,
}

#[tauri::command]
pub async fn workshop_origin(
    state: State<'_, AppState>,
    session: Session<'_>,
    ticket: u64,
) -> CommandResult<OriginReport> {
    let ((hash, fp), mut cancel) = {
        let s = lock(&session);
        s.check(ticket)?;
        (
            s.hashes
                .clone()
                .ok_or_else(|| AppError::new("No imported file"))?,
            s.cancel.as_ref().ok_or_else(changed)?.subscribe(),
        )
    };
    let lookup = async {
        let mut out = Vec::new();
        let mut errors = Vec::new();
        let mr = &state.clients.modrinth;
        match async {
            let versions = mr
                .versions_by_hashes(std::slice::from_ref(&hash), HashAlgorithm::Sha1)
                .await?;
            match versions.get(&hash) {
                Some(v) => mr.project(&v.project_id).await.map(Some),
                None => Ok(None),
            }
        }
        .await
        {
            Ok(Some(p)) => out.push(origin("Modrinth", p)),
            Ok(None) => (),
            Err(e) => errors.push(format!("Modrinth: {e}")),
        }
        if let Some(cf) = &state.clients.curseforge {
            match async {
                let versions = cf.versions_by_fingerprints(&[fp]).await?;
                match versions.get(&fp).filter(|v| {
                    v.files.iter().any(|f| {
                        f.hashes
                            .sha1
                            .as_deref()
                            .is_some_and(|h| h.eq_ignore_ascii_case(&hash))
                    })
                }) {
                    Some(v) => cf.project(&v.project_id).await.map(Some),
                    None => Ok(None),
                }
            }
            .await
            {
                Ok(Some(p)) => out.push(origin("CurseForge", p)),
                Ok(None) => (),
                Err(e) => errors.push(format!("CurseForge: {e}")),
            }
        }
        lock(&session).check(ticket)?;
        Ok(OriginReport {
            matches: out,
            errors,
        })
    };
    tokio::select! {
        _ = cancel.changed() => Err(changed()),
        result = tokio::time::timeout(Duration::from_secs(25), lookup) => result.map_err(|_| AppError::new("Catalog lookup timed out"))?,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires a local Ollama daemon and K0T1K_TEST_OLLAMA_MODEL"]
    async fn local_ollama_generates_builds_and_ports_a_recipe_mod() {
        let model =
            std::env::var("K0T1K_TEST_OLLAMA_MODEL").expect("choose an installed local model");
        assert!(!model.contains("cloud"));
        let endpoint = "http://127.0.0.1:11434/api/chat";
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        k0t1k_core::ai::write_settings(
            &k0t1k_core::paths::Paths::new(&root),
            &serde_json::json!({"provider":"ollama","model":model,"endpoint":endpoint}),
        )
        .unwrap();
        let state = AppState::new(crate::datadir::DataLocation {
            root: root.clone(),
            exe_dir: root,
            source: crate::datadir::DataDirSource::Custom,
        })
        .unwrap();
        let project = generate_project(
            &state,
            endpoint,
            &model,
            "Create exactly one shapeless recipe: four minecraft:snowball make one minecraft:ice.",
        )
        .await
        .unwrap();
        assert_eq!(
            project.recipe_previews(),
            ["4 × minecraft:snowball → 1 × minecraft:ice"]
        );
        let original = project.build(Target::V120).unwrap();
        let port = Project::import(&original)
            .unwrap()
            .build(Target::V121)
            .unwrap();
        assert_ne!(original, port);
        assert!(Project::import(&port).unwrap() == project);
        println!(
            "{model}: {:?}; built {} bytes (1.20.1), ported {} bytes (1.21.1)",
            project.recipe_previews(),
            original.len(),
            port.len()
        );
    }

    #[test]
    fn clearing_a_workshop_invalidates_pending_results() {
        let mut s = Workshop::default();
        let (id, rx) = s.begin();
        s.invalidate();
        assert!(*rx.borrow());
        assert!(s.store(id, "old".into(), Err("old".into()), None).is_err());
        assert!(s.info.is_none());
    }
}
