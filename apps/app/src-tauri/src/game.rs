//! Steps shared by creating, importing and launching instances.

use k0t1k_core::tr_fmt;
use k0t1k_core::component::ComponentSpec;
use k0t1k_core::install::install_game;
use k0t1k_core::instance::Instance;
use k0t1k_core::meta::MetaClient;
use k0t1k_core::paths::Paths;
use k0t1k_core::profile::library::RuntimeContext;
use k0t1k_core::profile::{LaunchProfile, ResolvedComponent, resolve_components};
use tauri::AppHandle;

use crate::error::CommandResult;
use crate::events::{self, progress_fn, tracked};
use crate::state::{AppState, GameInstall};

/// `os.arch` of a Java matching this machine; the real value is known only once a Java is chosen.
pub fn host_java_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "x86" => "x86",
        other => other,
    }
}

/// Resolves the components through the meta server, falling back to the cached meta when the
/// network fails. The flag tells whether the meta server was used.
pub async fn resolve(paths: &Paths, http: &reqwest::Client, specs: Vec<ComponentSpec>) -> CommandResult<(Vec<ResolvedComponent>, bool)> {
    match resolve_components(&MetaClient::with_http(paths, false, http.clone()), specs.clone()).await {
        Ok(components) => Ok((components, true)),
        Err(online_error) => match resolve_components(&MetaClient::new(paths, true), specs).await {
            Ok(components) => Ok((components, false)),
            Err(_) => Err(online_error.into()),
        },
    }
}

/// Downloads libraries and assets of a new instance in the background, so its first launch is fast.
pub fn spawn_game_install(app: AppHandle, state: AppState, instance: Instance, components: Vec<ResolvedComponent>) {
    let task = format!("game:{}", instance.id);
    let title = tr_fmt!("Downloading the game: {}", "Загрузка игры: {}", instance.name);
    // Held until the handle is registered: the task removes itself from the map when it ends.
    let mut installs = state.game_installs();
    // Checked under the lock the updater takes after raising the flag. The next launch installs the game instead.
    if crate::update::quitting() {
        tracing::info!("not installing the game of {} while the launcher restarts for an update", instance.id);
        return;
    }
    let handle = tauri::async_runtime::spawn({
        let state = state.clone();
        let (task, title, id) = (task, title.clone(), instance.id.clone());
        let game_dir = instance.game_dir(&state.paths);
        async move {
            let progress = progress_fn(&app, &task, &title);
            let install = async {
                let profile = LaunchProfile::build(&components, RuntimeContext::host(host_java_arch()))?;
                let _installing = state.install_lock.lock().await;
                install_game(&state.http, &state.paths, &profile, &task, &progress).await?;
                k0t1k_core::client::install_files(&state.http, &game_dir, &profile, &task, &progress).await?;
                Ok(())
            };
            // A failure is reported to the UI by `tracked` as an error event; the next launch retries.
            let _ = tracked(&app, &task, &title, install).await;
            state.game_installs().remove(&id);
        }
    });
    installs.insert(instance.id, GameInstall { title, task: handle });
}

/// Stops the background install of the instance's game files, if one is running, and ends its
/// progress row as cancelled.
pub fn cancel_game_install(app: &AppHandle, state: &AppState, instance_id: &str) {
    let install = state.game_installs().remove(instance_id);
    if let Some(install) = install {
        install.task.abort();
        events::cancelled(app, &format!("game:{instance_id}"), &install.title);
    }
}
