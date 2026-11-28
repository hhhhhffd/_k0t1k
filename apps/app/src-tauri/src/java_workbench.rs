//! The project belongs to the player. The agent sees a selected snapshot, Gradle builds a disposable
//! copy, and neither a successful build nor a model response writes into a live instance.
mod io;
mod repair;
mod target;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use k0t1k_core::ai::{Message, Role};
use k0t1k_core::component::MINECRAFT_UID;
use k0t1k_core::content::{self, ResourceKind};
use k0t1k_core::download::{Checksum, download_checked};
use k0t1k_core::java_workshop::{self as java, JavaProject, SourcePreview, SourceSet};
use k0t1k_core::meta::Loader;
use k0t1k_core::workshop_loom::{self as loom, LoomTarget};
use k0t1k_core::workshop_runner::GradleWorkspace;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::watch;

use crate::error::{AppError, CommandResult};
use crate::state::AppState;
use crate::workshop_agent::{self, Proposal};

const HISTORY_MESSAGES: usize = 32;
const MAX_REPAIRS: usize = 2;
const MAX_DIAGNOSTICS: usize = 24 * 1024;
type Store<'a> = State<'a, Mutex<Desk>>;
type Libraries = BTreeMap<String, Arc<Vec<u8>>>;

#[derive(Default)]
pub struct Desk {
    revision: u64,
    draft: Option<Draft>,
    decompiler_java: Option<PathBuf>,
    job: Option<Running>,
}
struct Draft {
    project: Arc<JavaProject>,
    workspace: Arc<GradleWorkspace>,
    environment: Option<LoomTarget>,
    minecraft: String,
    file_name: Option<String>,
    files: SourceSet,
    libraries: Libraries,
    messages: Vec<Message>,
    changes: Vec<SourcePreview>,
    deletes: Vec<String>,
    artifact: Option<Arc<Vec<u8>>>,
    // A JAR built from staged changes is promoted only when exactly those changes are accepted.
    candidate: Option<Arc<Vec<u8>>>,
    diagnostics: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    revision: u64,
    name: String,
    entrypoint: String,
    minecraft: String,
    imported: bool,
    file_name: Option<String>,
    needs_sources: bool,
    environment: Option<LoomTarget>,
    dependencies: Vec<String>,
    files: Vec<SourcePreview>,
    messages: Vec<Message>,
    proposal: Vec<SourcePreview>,
    deletes: Vec<String>,
    diagnostics: Option<String>,
    checked_proposal: bool,
    built: bool,
}
impl Draft {
    fn pending(&self) -> bool {
        !self.changes.is_empty() || !self.deletes.is_empty()
    }
    fn note(&mut self, role: Role, content: String) {
        if self.messages.len() >= HISTORY_MESSAGES {
            self.messages.remove(0);
        }
        self.messages.push(Message { role, content });
    }
    fn reset_proposal(&mut self) {
        self.changes.clear();
        self.deletes.clear();
        self.candidate = None;
    }
    fn context(&self) -> String {
        serde_json::json!({"minecraft": self.minecraft, "loader": "Fabric", "environment":self.environment,
            "projectName":self.project.name, "id":self.project.id, "entrypoint": self.project.entrypoint, "source":self.file_name,
            "attachedLibraries": self.libraries.keys().collect::<Vec<_>>()}).to_string()
    }
}
impl Desk {
    pub(crate) fn has_project(&self) -> bool {
        self.draft.is_some() || self.job.is_some()
    }
    fn check(&self, revision: Option<u64>) -> CommandResult<()> {
        if self.draft.as_ref().map(|_| self.revision) == revision {
            Ok(())
        } else {
            Err(AppError::new(
                "The project changed; reopen its current revision",
            ))
        }
    }
    fn idle(&self) -> CommandResult<()> {
        if self.job.is_some() {
            Err(AppError::new("Another project operation is running"))
        } else {
            Ok(())
        }
    }
    fn view(&self) -> Option<View> {
        self.draft.as_ref().map(|d| {
            let files = d.files.previews();
            View {
                revision: self.revision,
                name: d.project.name.clone(),
                entrypoint: d.project.entrypoint.clone(),
                minecraft: d.minecraft.clone(),
                imported: d.file_name.is_some(),
                file_name: d.file_name.clone(),
                needs_sources: d.project.needs_sources(&files),
                environment: d.environment.clone(),
                dependencies: d.libraries.keys().cloned().collect(),
                files,
                messages: d.messages.clone(),
                proposal: d.changes.clone(),
                deletes: d.deletes.clone(),
                diagnostics: d.diagnostics.clone(),
                checked_proposal: d.candidate.is_some(),
                built: d.artifact.is_some(),
            }
        })
    }
    fn changed(&mut self) -> View {
        self.revision += 1;
        self.view().expect("active workshop draft")
    }
    fn draft(&mut self, revision: u64) -> CommandResult<&mut Draft> {
        self.check(Some(revision))?;
        self.draft
            .as_mut()
            .ok_or_else(|| AppError::new("No project"))
    }
    fn review(&mut self, revision: u64, apply: bool) -> CommandResult<View> {
        self.idle()?;
        let d = self.draft(revision)?;
        if apply && d.pending() {
            d.files = apply_to(&d.files, &d.changes, &d.deletes)?;
            d.artifact = d.candidate.take();
            d.diagnostics = None;
        }
        d.reset_proposal();
        Ok(self.changed())
    }
}
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
fn apply_to(
    current: &SourceSet,
    changes: &[SourcePreview],
    deletes: &[String],
) -> CommandResult<SourceSet> {
    let mut files = current.previews();
    let removed: BTreeSet<&str> = deletes.iter().map(String::as_str).collect();
    if removed.len() != deletes.len() || changes.iter().any(|f| removed.contains(f.path.as_str())) {
        return Err(AppError::new("Conflicting edits to the same file"));
    }
    let before = files.len();
    files.retain(|f| !removed.contains(f.path.as_str()));
    if before - files.len() != removed.len() {
        return Err(AppError::new(
            "Cannot delete a file outside the current snapshot",
        ));
    }
    let mut out = SourceSet::new(files)?;
    out.apply(changes.to_vec())?;
    Ok(out)
}
fn difference(original: &SourceSet, candidate: &SourceSet) -> (Vec<SourcePreview>, Vec<String>) {
    let old: BTreeMap<_, _> = original
        .previews()
        .into_iter()
        .map(|f| (f.path, f.content))
        .collect();
    let new = candidate.previews();
    let names: BTreeSet<_> = new.iter().map(|f| f.path.as_str()).collect();
    let deletes = old
        .keys()
        .filter(|name| !names.contains(name.as_str()))
        .cloned()
        .collect();
    let changes = new
        .into_iter()
        .filter(|f| old.get(&f.path) != Some(&f.content))
        .collect();
    (changes, deletes)
}

struct Running {
    cancel: watch::Sender<bool>,
    progress: Arc<Mutex<String>>,
}
struct Job<'a> {
    store: &'a Mutex<Desk>,
    cancel: watch::Receiver<bool>,
    progress: Arc<Mutex<String>>,
}
impl<'a> Job<'a> {
    fn begin(store: &'a Mutex<Desk>, revision: Option<u64>, stage: &str) -> CommandResult<Self> {
        let mut d = lock(store);
        d.check(revision)?;
        d.idle()?;
        if crate::update::quitting() {
            return Err(AppError::new("The launcher is restarting"));
        }
        let (tx, rx) = watch::channel(false);
        let progress = Arc::new(Mutex::new(stage.into()));
        d.job = Some(Running {
            cancel: tx,
            progress: progress.clone(),
        });
        Ok(Self {
            store,
            cancel: rx,
            progress,
        })
    }
    fn check(&self) -> CommandResult<()> {
        if *self.cancel.borrow() {
            Err(AppError::new("Operation cancelled"))
        } else {
            Ok(())
        }
    }
    fn stage(&self, stage: &str) {
        *lock(&self.progress) = stage.chars().take(500).collect();
    }
    async fn wait<T>(
        &self,
        future: impl std::future::Future<Output = CommandResult<T>>,
    ) -> CommandResult<T> {
        self.check()?;
        let mut cancel = self.cancel.clone();
        tokio::select! { value=future=> value, _=cancel.changed()=>Err(AppError::new("Operation cancelled")) }
    }
}
impl Drop for Job<'_> {
    fn drop(&mut self) {
        lock(self.store).job = None;
    }
}
#[tauri::command]
pub fn java_workshop_status(store: Store<'_>) -> Option<View> {
    lock(&store).view()
}
#[tauri::command]
pub fn java_workshop_cancel(store: Store<'_>) {
    if let Some(job) = &lock(&store).job {
        job.cancel.send_replace(true);
    }
}
#[tauri::command]
pub fn java_workshop_progress(store: Store<'_>) -> Option<String> {
    let progress = lock(&store).job.as_ref()?.progress.clone();
    Some(lock(&progress).clone())
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Input {
    New {
        id: String,
        name: String,
    },
    Installed {
        instance_id: String,
        file_name: String,
    },
    PickJar {
        expected_name: Option<String>,
        granted_path: Option<PathBuf>,
    },
    PickProject,
}

async fn open_draft(
    state: &AppState,
    project: JavaProject,
    minecraft: String,
    file_name: Option<String>,
    native_project: bool,
    job: &Job<'_>,
) -> CommandResult<Draft> {
    let mut files = SourceSet::new(project.initial_sources(&minecraft)?)?;
    let environment = if native_project {
        None
    } else {
        job.stage("Resolving Minecraft, Fabric Loader, Loom and Fabric API");
        let target = job
            .wait(async { Ok(loom::resolve(&state.http, &minecraft).await?) })
            .await?;
        let scripts = loom::scaffold(&target)?
            .into_iter()
            .map(|(path, data)| {
                Ok(SourcePreview {
                    path,
                    content: String::from_utf8(data)?,
                })
            })
            .collect::<CommandResult<Vec<_>>>()?;
        files.apply(scripts)?;
        Some(target)
    };
    Ok(Draft {
        project: Arc::new(project),
        workspace: Arc::new(GradleWorkspace::new()?),
        environment,
        minecraft,
        file_name,
        files,
        libraries: BTreeMap::new(),
        messages: vec![],
        changes: vec![],
        deletes: vec![],
        artifact: None,
        candidate: None,
        diagnostics: None,
    })
}
#[tauri::command]
pub async fn java_workshop_start(
    app: AppHandle,
    state: State<'_, AppState>,
    store: Store<'_>,
    expected: Option<u64>,
    minecraft: String,
    input: Input,
) -> CommandResult<Option<View>> {
    if minecraft.is_empty()
        || minecraft.len() > 80
        || !minecraft
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || minecraft.starts_with('.')
    {
        return Err(AppError::new("Choose a Minecraft version"));
    }
    let job = Job::begin(&store, expected, "Opening project")?;
    let native = matches!(input, Input::PickProject);
    let Some((project, name)) = io::open_input(app, &state, input).await? else {
        return Ok(None);
    };
    job.check()?;
    let draft = open_draft(&state, project, minecraft, name, native, &job).await?;
    let mut d = lock(&store);
    d.check(expected)?;
    job.check()?;
    d.draft = Some(draft);
    Ok(Some(d.changed()))
}
#[tauri::command]
pub async fn java_workshop_retarget(
    state: State<'_, AppState>,
    store: Store<'_>,
    revision: u64,
    minecraft: String,
) -> CommandResult<View> {
    if minecraft.is_empty()
        || minecraft.len() > 80
        || !minecraft
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        || minecraft.starts_with('.')
    {
        return Err(AppError::new("Choose a Minecraft version"));
    }
    let job = Job::begin(&store, Some(revision), "Updating build target")?;
    let (files, old) = {
        let mut desk = lock(&store);
        let d = desk.draft(revision)?;
        if d.pending() {
            return Err(AppError::new(
                "Review current changes before switching targets",
            ));
        }
        (d.files.clone(), d.environment.clone())
    };
    let next = if old.is_some() {
        Some(
            job.wait(async { Ok(loom::resolve(&state.http, &minecraft).await?) })
                .await?,
        )
    } else {
        None
    };
    let files = target::switch(&files, old.as_ref(), next.as_ref(), &minecraft)?;
    let mut desk = lock(&store);
    job.check()?;
    let d = desk.draft(revision)?;
    d.files = files;
    d.environment = next;
    d.minecraft = minecraft;
    d.artifact = None;
    d.candidate = None;
    d.diagnostics = None;
    Ok(desk.changed())
}
#[tauri::command]
pub async fn java_workshop_sources(
    app: AppHandle,
    store: Store<'_>,
    revision: u64,
) -> CommandResult<Option<View>> {
    let job = Job::begin(&store, Some(revision), "Reading Java sources")?;
    let sources = tokio::task::spawn_blocking(move || -> CommandResult<_> {
        let Some(p) = app.dialog().file().blocking_pick_folder() else {
            return Ok(None);
        };
        Ok(Some(io::read_sources(&p.into_path()?)?))
    })
    .await??;
    let Some(sources) = sources else {
        return Ok(None);
    };
    let mut desk = lock(&store);
    job.check()?;
    let d = desk.draft(revision)?;
    let mut keep = SourceSet::new(
        d.files
            .previews()
            .into_iter()
            .filter(|f| !f.path.ends_with(".java"))
            .collect(),
    )?;
    keep.apply(sources)?;
    d.files = keep;
    d.reset_proposal();
    d.artifact = None;
    d.diagnostics = None;
    Ok(Some(desk.changed()))
}
#[tauri::command]
pub async fn java_workshop_add_library(
    app: AppHandle,
    store: Store<'_>,
    revision: u64,
    mod_dependency: bool,
) -> CommandResult<Option<View>> {
    let job = Job::begin(&store, Some(revision), "Reading library")?;
    let Some((name, bytes)) = io::pick_library(app, mod_dependency).await? else {
        return Ok(None);
    };
    let mut desk = lock(&store);
    job.check()?;
    let d = desk.draft(revision)?;
    if d.libraries.keys().any(|k| k.eq_ignore_ascii_case(&name)) {
        return Err(AppError::new("This library is already attached"));
    }
    if d.libraries.len() >= 128
        || d.libraries.values().map(|v| v.len()).sum::<usize>() + bytes.len() > 256 * 1024 * 1024
    {
        return Err(AppError::new(
            "Attached JARs exceed the project memory budget",
        ));
    }
    d.libraries.insert(name, Arc::new(bytes));
    d.artifact = None;
    d.candidate = None;
    d.diagnostics = None;
    Ok(Some(desk.changed()))
}
#[tauri::command]
pub async fn java_workshop_recover(
    app: AppHandle,
    state: State<'_, AppState>,
    store: Store<'_>,
    revision: u64,
) -> CommandResult<Option<View>> {
    let job = Job::begin(&store, Some(revision), "Recovering Java sources locally")?;
    let (project, old_java) = {
        let mut desk = lock(&store);
        let d = desk.draft(revision)?;
        if d.pending() || !d.project.needs_sources(&d.files.previews()) {
            return Err(AppError::new(
                "Review current changes or attach a JAR without sources first",
            ));
        }
        (d.project.clone(), desk.decompiler_java.clone())
    };
    let Some(java_bin) = io::pick_decompiler_java(app, old_java).await? else {
        return Ok(None);
    };
    job.check()?;
    let tool = state
        .paths
        .cache_dir()
        .join("java-workshop/vineflower-1.12.0.jar");
    job.wait(async {Ok(download_checked(&state.http,"https://repo.maven.apache.org/maven2/org/vineflower/vineflower/1.12.0/vineflower-1.12.0.jar",&tool,Some(&Checksum::Sha256("1dfcfe974395734fa467ce620661c7623d05ba83670de0529b1fbd63ff548b9d".into()))).await?)}).await?;
    let bin = java_bin.clone();
    let recovered =
        tokio::task::spawn_blocking(move || java::decompile(&project, &bin, &tool)).await??;
    let mut desk = lock(&store);
    job.check()?;
    let d = desk.draft(revision)?;
    apply_to(&d.files, &recovered, &[])?;
    d.changes = recovered;
    desk.decompiler_java = Some(java_bin);
    Ok(Some(desk.changed()))
}

#[tauri::command]
pub async fn java_workshop_ask(
    state: State<'_, AppState>,
    store: Store<'_>,
    revision: u64,
    destination: String,
    model: String,
    message: String,
    include_diagnostics: bool,
) -> CommandResult<View> {
    let job = Job::begin(&store, Some(revision), "Reading and editing project files")?;
    let instruction = message.trim();
    if instruction.is_empty() || instruction.chars().count() > 4000 {
        return Err(AppError::new("Enter a request of up to 4000 characters"));
    }
    let (files, context, history, diagnostics) = {
        let mut desk = lock(&store);
        let d = desk.draft(revision)?;
        if d.pending() {
            return Err(AppError::new("Review the pending changes first"));
        }
        if d.project.needs_sources(&d.files.previews()) {
            return Err(AppError::new(
                "Attach or recover the Java sources before asking for a port",
            ));
        }
        (
            d.files.clone(),
            d.context(),
            d.messages.clone(),
            if include_diagnostics {
                d.diagnostics.clone()
            } else {
                None
            },
        )
    };
    let Proposal {
        reply,
        changes,
        deletes,
    } = workshop_agent::run(
        &state,
        &destination,
        &model,
        instruction,
        &context,
        &history,
        &files,
        diagnostics.as_deref(),
        job.cancel.clone(),
    )
    .await?;
    apply_to(&files, &changes, &deletes)?;
    let mut desk = lock(&store);
    job.check()?;
    let d = desk.draft(revision)?;
    d.note(Role::User, instruction.into());
    d.note(Role::Assistant, reply);
    d.changes = changes;
    d.deletes = deletes;
    d.candidate = None;
    Ok(desk.changed())
}
#[tauri::command]
pub fn java_workshop_review(store: Store<'_>, revision: u64, apply: bool) -> CommandResult<View> {
    lock(&store).review(revision, apply)
}

struct Snapshot {
    project: Arc<JavaProject>,
    workspace: Arc<GradleWorkspace>,
    minecraft: String,
    files: SourceSet,
    libraries: Libraries,
}
impl Snapshot {
    fn from(d: &Draft) -> Self {
        Self {
            project: d.project.clone(),
            workspace: d.workspace.clone(),
            minecraft: d.minecraft.clone(),
            files: d.files.clone(),
            libraries: d.libraries.clone(),
        }
    }
    fn materialize(&self, candidate: &[SourcePreview]) -> CommandResult<BTreeMap<String, Vec<u8>>> {
        let mut files = self.project.workspace_files(candidate, &self.minecraft)?;
        for (path, bytes) in &self.libraries {
            if files.contains_key(path) {
                return Err(AppError::new(format!(
                    "Dependency conflicts with project file {path}"
                )));
            }
            files.insert(path.clone(), bytes.to_vec());
        }
        Ok(files)
    }
    async fn build(
        &self,
        candidate: &SourceSet,
        network: bool,
        job: &Job<'_>,
    ) -> CommandResult<Vec<u8>> {
        let sources = candidate.previews();
        if self.project.needs_sources(&sources) {
            return Err(AppError::new(
                "The original JAR has compiled classes but no corresponding sources",
            ));
        }
        let files = self.materialize(&sources)?;
        job.check()?;
        let output = self
            .workspace
            .build(&files, network, job.cancel.clone(), |s| job.stage(s))
            .await?;
        job.check()?;
        job.stage("Checking production JAR");
        let p = self.project.clone();
        let mc = self.minecraft.clone();
        tokio::task::spawn_blocking(move || ->CommandResult<_> {
            let mut valid=None;let mut errors=Vec::new();
            for bytes in output {match p.check_gradle_artifact(&bytes,&sources,&mc){
                Ok(())=>{if valid.is_some(){return Err(AppError::new("The build produced multiple matching production JARs; choose a single output in the Gradle project"));}valid=Some(bytes);}
                Err(e)=>errors.push(e.to_string())
            }}
            valid.ok_or_else(||AppError::new(format!("No verified production JAR for {} on {mc}. {}",p.id,errors.join("; "))))
        }).await?
    }
}
fn log_excerpt(error: &AppError) -> String {
    let text = k0t1k_core::mclogs::redact(&error.to_string(), &[]);
    if text.len() <= MAX_DIAGNOSTICS {
        return text;
    }
    let mut start = MAX_DIAGNOSTICS / 4;
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = text.len() - (MAX_DIAGNOSTICS - MAX_DIAGNOSTICS / 4 - 32);
    while !text.is_char_boundary(end) {
        end += 1;
    }
    format!(
        "{}\n[build log truncated]\n{}",
        &text[..start],
        &text[end..]
    )
}
#[tauri::command]
pub async fn java_workshop_build(
    store: Store<'_>,
    revision: u64,
    allow_network: bool,
) -> CommandResult<View> {
    let job = Job::begin(&store, Some(revision), "Starting Gradle build")?;
    let snapshot = {
        let mut desk = lock(&store);
        let d = desk.draft(revision)?;
        if d.pending() {
            return Err(AppError::new("Review the proposed changes before building"));
        }
        Snapshot::from(d)
    };
    let result = snapshot.build(&snapshot.files, allow_network, &job).await;
    let mut desk = lock(&store);
    job.check()?;
    let d = desk.draft(revision)?;
    match result {
        Ok(bytes) => {
            d.artifact = Some(Arc::new(bytes));
            d.diagnostics = None;
        }
        Err(e) => {
            d.artifact = None;
            d.diagnostics = Some(log_excerpt(&e));
        }
    }
    Ok(desk.changed())
}
#[tauri::command]
pub async fn java_workshop_verify(
    state: State<'_, AppState>,
    store: Store<'_>,
    revision: u64,
    destination: String,
    model: String,
    allow_network: bool,
) -> CommandResult<View> {
    verify_candidate(
        &state,
        &store,
        revision,
        &destination,
        &model,
        allow_network,
    )
    .await
}
async fn verify_candidate(
    state: &AppState,
    store: &Mutex<Desk>,
    revision: u64,
    destination: &str,
    model: &str,
    allow_network: bool,
) -> CommandResult<View> {
    let job = Job::begin(store, Some(revision), "Checking the candidate project")?;
    let (snap, mut candidate, context, mut history) = {
        let mut desk = lock(&store);
        let d = desk.draft(revision)?;
        (
            Snapshot::from(d),
            apply_to(&d.files, &d.changes, &d.deletes)?,
            d.context(),
            d.messages.clone(),
        )
    };
    let mut log = None;
    let mut verified = None;
    let mut replies = vec![];
    for attempt in 0..=MAX_REPAIRS {
        job.check()?;
        // The network permission applies to the submitted candidate, not to later changes
        // a model may make to an executable Gradle script. Repairs use only the draft cache.
        match snap.build(&candidate, allow_network && attempt == 0, &job).await {
            Ok(bytes) => {
                log = None;
                verified = Some(Arc::new(bytes));
                break;
            }
            Err(e) => {
                job.check()?;
                log = Some(log_excerpt(&e));
            }
        }
        if attempt == MAX_REPAIRS {
            break;
        }
        let imports = repair::removed_imports(&snap.files, &candidate, log.as_deref().unwrap_or_default());
        if !imports.is_empty() {
            job.stage("Restoring missing type imports from the reviewed sources");
            candidate.apply(imports)?;
            continue;
        }
        job.stage("Preparing a repair from the Gradle diagnostics");
        let fix = workshop_agent::run(state, destination, model,
            "Fix the first actionable compiler or build error in the current files. Prefer editing the affected lines. Keep still-used imports, package, entrypoints and the requested behavior. Do not disable checks, remapping or dependencies to fake success.",
            &context, &history, &candidate, log.as_deref(), job.cancel.clone()).await;
        let fix = match fix {
            Ok(v) => v,
            Err(e) => {
                job.check()?;
                log = Some(format!("{}\n\nAgent: {e}", log.take().unwrap_or_default()));
                break;
            }
        };
        replies.push(fix.reply.clone());
        history.push(Message {
            role: Role::Assistant,
            content: fix.reply,
        });
        if fix.changes.is_empty() && fix.deletes.is_empty() {
            break;
        }
        candidate = apply_to(&candidate, &fix.changes, &fix.deletes)?;
    }
    let (changes, deletes) = difference(&snap.files, &candidate);
    let mut desk = lock(&store);
    job.check()?;
    let d = desk.draft(revision)?;
    for reply in replies {
        d.note(Role::Assistant, reply);
    }
    d.changes = changes;
    d.deletes = deletes;
    d.diagnostics = log;
    if d.pending() {
        d.candidate = verified;
    } else {
        d.artifact = verified;
        d.candidate = None;
    }
    Ok(desk.changed())
}
#[tauri::command]
pub async fn java_workshop_export_project(
    app: AppHandle,
    store: Store<'_>,
    revision: u64,
) -> CommandResult<bool> {
    let job = Job::begin(&store, Some(revision), "Exporting reviewed source project")?;
    let snap = {
        let mut desk = lock(&store);
        let d = desk.draft(revision)?;
        if d.pending() {
            return Err(AppError::new(
                "Review the changes before exporting the project",
            ));
        }
        Snapshot::from(d)
    };
    let name = format!("{}-{}-project.zip", snap.project.id, snap.minecraft);
    let bytes = tokio::task::spawn_blocking(move || {
        io::zip_project(snap.materialize(&snap.files.previews())?)
    })
    .await??;
    job.check()?;
    io::save(app, name, "zip", bytes).await
}
#[tauri::command]
pub async fn java_workshop_export(
    app: AppHandle,
    store: Store<'_>,
    revision: u64,
) -> CommandResult<bool> {
    let _job = Job::begin(&store, Some(revision), "Saving built JAR")?;
    let (name, data) = {
        let mut desk = lock(&store);
        let d = desk.draft(revision)?;
        if d.pending() {
            return Err(AppError::new("Review current changes before export"));
        }
        (
            format!("{}-{}.jar", d.project.id, d.minecraft),
            d.artifact
                .clone()
                .ok_or_else(|| AppError::new("Build a JAR first"))?,
        )
    };
    io::save(app, name, "jar", data.to_vec()).await
}
#[tauri::command]
pub async fn java_workshop_install(
    state: State<'_, AppState>,
    store: Store<'_>,
    revision: u64,
    instance_id: String,
) -> CommandResult<String> {
    let job = Job::begin(&store, Some(revision), "Installing verified JAR")?;
    let _stopped = state.edit_stopped_instance(&instance_id)?;
    let instance = crate::content::instance_of(&state, &instance_id).await?;
    let (id, mc, bytes) = {
        let mut desk = lock(&store);
        let d = desk.draft(revision)?;
        if d.pending() {
            return Err(AppError::new("Review current changes first"));
        }
        (
            d.project.id.clone(),
            d.minecraft.clone(),
            d.artifact
                .clone()
                .ok_or_else(|| AppError::new("Build a JAR first"))?,
        )
    };
    if !instance
        .components
        .iter()
        .any(|c| c.uid == MINECRAFT_UID && !c.disabled && c.version == mc)
        || content::modcompat::loader_of_components(&instance.components)
            != Some(content::Loader::Fabric)
    {
        return Err(AppError::new(
            "Choose a stopped instance with matching Minecraft and an active Fabric loader",
        ));
    }
    let loader = instance
        .components
        .iter()
        .find(|c| !c.disabled && c.uid == Loader::Fabric.uid())
        .map(|c| c.version.clone())
        .ok_or_else(|| AppError::new("No active Fabric Loader"))?;
    let instances = state.paths.instances_dir();
    job.check()?;
    tokio::task::spawn_blocking(move || -> CommandResult<_> {
        if !java::inspect_jar(&bytes)?.supports_fabric_loader(&loader) {
            return Err(AppError::new("The built mod does not declare compatibility with this Fabric loader version"));
        }
        let dir = io::checked_game_dir(&instances, &instance.id, true)?;
        if content::scan_resources(&dir, ResourceKind::Mod)?.iter().any(|r| r.enabled && r.metadata.as_ref().is_some_and(|m| m.id == id)) {
            return Err(AppError::new("A mod with this ID is already enabled. Disable it before installing the new build."));
        }
        Ok(content::write_resource_new(&dir, ResourceKind::Mod, &format!("{id}-{mc}.jar"), &bytes)?)
    }).await?
}
#[tauri::command]
pub fn java_workshop_clear(store: Store<'_>, revision: u64) -> CommandResult<()> {
    let old = {
        let mut desk = lock(&store);
        desk.check(Some(revision))?;
        desk.idle()?;
        desk.draft.take()
    };
    drop(old);
    Ok(())
}

#[cfg(test)]
mod tests;
