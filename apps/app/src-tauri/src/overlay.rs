//! The in-game overlay agent (repository `hhhhhffd/_k0t1k-overlay`): a plugin like RatScan, with a
//! baseline embedded in the binary and signed releases installed by the update check (see `plugins`).

use k0t1k_core::component::MINECRAFT_UID;
use k0t1k_core::i18n::{self, tr};
use k0t1k_core::instance::{EffectiveSettings, Instance};
use k0t1k_core::{overlay, tr_fmt};
use tauri::State;

use crate::error::{AppError, CommandResult, blocking};
use crate::events::GameLog;
use crate::plugins;
use crate::state::AppState;

/// JVM arguments that load the overlay into a launch; none when it is off or the game is older than the overlay supports.
/// A failure to place the jar is logged and the game starts without the overlay.
pub async fn agent_args(state: &AppState, instance: &Instance, settings: &EffectiveSettings, log: &GameLog) -> Vec<String> {
    if !settings.overlay {
        return Vec::new();
    }
    let minecraft = instance.components.iter().find(|component| component.uid == MINECRAFT_UID).map_or("", |component| component.version.as_str());
    if !overlay::supports(minecraft) {
        log.line("launcher", tr("The overlay needs Minecraft 1.8 or newer; starting without it", "Оверлею нужен Minecraft 1.8 или новее; запуск без него"));
        return Vec::new();
    }
    let dir = state.paths.overlay_dir();
    // this launch is already registered, so one entry means no other game holds an old jar
    let no_other_game = state.running().len() <= 1;
    let (target, state) = (dir.clone(), state.clone());
    let placed = blocking(move || {
        let (version, bytes) = plugins::overlay_jar(&state)?;
        let jar = overlay::install_jar(&target, &version, &bytes)?;
        let cleanup = if no_other_game { overlay::remove_old_jars(&target, &version).err() } else { None };
        Ok((jar, cleanup))
    })
    .await;
    match placed {
        Ok((jar, cleanup)) => {
            if let Some(error) = cleanup {
                log.line("launcher", &tr_fmt!("Cannot remove an old overlay version: {error}", "Не удалось удалить старую версию оверлея: {error}"));
            }
            let mut args = overlay::agent_args(&jar, &dir, i18n::language(), settings.overlay_scale);
            if cfg!(windows) && let Ok(exe) = std::env::current_exe() {
                let portable = std::env::args_os().any(|arg| arg == crate::onboarding::PORTABLE_HERE);
                args.push(format!("-Dk0t1k.screenshotEditor.executable={}", exe.display()));
                args.push(format!("-Dk0t1k.screenshotEditor.instanceId={}", instance.id));
                args.push(format!("-Dk0t1k.screenshotEditor.portableHere={portable}"));
            }
            args
        }
        Err(error) => {
            log.line("launcher", &tr_fmt!("Cannot prepare the overlay, starting without it: {error}", "Не удалось подготовить оверлей, запуск без него: {error}"));
            Vec::new()
        }
    }
}

/// Deletes the overlay's chat history. Refused while a game runs, because the overlay writes to it.
#[tauri::command]
pub async fn clear_overlay_history(state: State<'_, AppState>) -> CommandResult<()> {
    if !state.running().is_empty() {
        return Err(AppError::new(tr("stop the game first", "сначала закройте игру")));
    }
    let dir = state.paths.overlay_dir();
    blocking(move || overlay::clear_history(&dir)).await
}

/// Hands the launcher's resolved theme to the overlay: it is written at every theme change and read by the
/// overlay at the start of a game and, while it runs, whenever the file changes.
#[tauri::command]
pub async fn set_overlay_theme(state: State<'_, AppState>, theme: overlay::OverlayTheme) -> CommandResult<()> {
    let dir = state.paths.overlay_dir();
    blocking(move || overlay::write_theme(&dir, &theme)).await
}
